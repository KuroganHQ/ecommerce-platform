//! Reviews Admin API (spec §11.7, WP16): the moderation queue, publish / reject / hide, and
//! the merchant's public reply. Staff role and up; every change is audited.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, RawQuery, State};
use axum::response::Response;
use commerce::reviews::export::ReviewExport;
use commerce::reviews::{self, Review, ReviewFilter, ReviewPage, Status};
use commerce::tenancy::Role;
use platform::Error;
use serde::Deserialize;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{
    IdParam, Paging, TenantHeader, csv_file, filter_params, in_tx, parse_json, path_id,
    query_params,
};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_reviews))
        .routes(routes!(export_reviews))
        .routes(routes!(set_review_status))
        .routes(routes!(set_review_reply))
}

/// Reviews, newest first.
#[utoipa::path(
    get,
    path = "/admin/v1/reviews",
    tag = "reviews",
    security(("staff_jwt" = [])),
    params(TenantHeader, ReviewFilter, Paging),
    responses(
        (status = 200, body = ReviewPage),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_reviews(
    staff: TenantStaff,
    State(s): State<AppState>,
    filter: RawQuery,
    paging: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<ReviewPage>, Error> {
    let filter: ReviewFilter = filter_params(filter)?;
    let paging = query_params(paging)?;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            reviews::list(tx, &filter, paging.cursor, paging.limit).await
        })
        .await?,
    ))
}

/// Every review the filter matches as a CSV file (UTF-8), in the words of the admin in
/// `locale`. `Content-Disposition` names the file.
/// Owner or admin, signed in within the last 15 minutes (A9); audited. More than 50 000 rows are refused with
/// `422 too_many_rows`.
#[utoipa::path(
    post,
    path = "/admin/v1/reviews/export",
    tag = "reviews",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = ReviewExport,
    responses(
        (status = 200, content_type = "text/csv", body = String),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn export_reviews(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let request: ReviewExport = parse_json(&body)?;
    let file = reviews::export::file_name(request.locale);
    let actor = &staff.user.user_id;
    let csv = reviews::export::export(&s.db, staff.tenant_id, actor, &request).await?;
    csv_file(&file, csv)
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewStatusInput {
    /// `published`, `rejected` (pending only) or `hidden` (published only).
    pub status: Status,
}

/// Publishes, rejects or hides a review.
#[utoipa::path(
    put,
    path = "/admin/v1/reviews/{id}/status",
    tag = "reviews",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = ReviewStatusInput,
    responses(
        (status = 200, body = Review),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "invalid_transition", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn set_review_status(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Review>, Error> {
    let id = path_id(id)?;
    let input: ReviewStatusInput = parse_json(&body)?;
    let actor = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            reviews::set_status(tx, actor, id, input.status).await
        })
        .await?,
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewReplyInput {
    /// The public reply (plain text, ≤ 2000 characters); `null` or blank removes it.
    pub reply: Option<String>,
}

/// Sets or removes the merchant's public reply.
#[utoipa::path(
    put,
    path = "/admin/v1/reviews/{id}/reply",
    tag = "reviews",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = ReviewReplyInput,
    responses(
        (status = 200, body = Review),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn set_review_reply(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Review>, Error> {
    let id = path_id(id)?;
    let input: ReviewReplyInput = parse_json(&body)?;
    let actor = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            reviews::set_reply(tx, actor, id, input.reply.as_deref()).await
        })
        .await?,
    ))
}
