use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use commerce::moving::run::{
    self, Access, FileCheck, FileUpload, Move, MoveList, NewFile, NewMove, Parts,
};
use commerce::moving::source::{self, Connected};
use commerce::tenancy::Role;
use platform::Error;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{
    IdParam, IdempotencyHeader, TenantHeader, create_idempotent, in_tx, parse_json, path_id,
};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_moves, create_move))
        .routes(routes!(get_move))
        .routes(routes!(upload_move_file, remove_move_file))
        .routes(routes!(check_move_file))
        .routes(routes!(set_move_access))
        .routes(routes!(get_old_shop))
        .routes(routes!(read_move))
        .routes(routes!(write_move))
        .routes(routes!(resume_move))
        .routes(routes!(cancel_move))
        .routes(routes!(retry_move_pictures))
}

fn file_path(path: Result<Path<(Uuid, String)>, PathRejection>) -> Result<(Uuid, String), Error> {
    path.map(|Path(p)| p).map_err(|_| Error::NotFound)
}

/// Moves of a whole shop, newest first; an open one is the first.
#[utoipa::path(
    get,
    path = "/admin/v1/moves",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = MoveList),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_moves(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<MoveList>, Error> {
    staff.require(Role::Admin)?;
    Ok(Json(in_tx(&s, staff.tenant_id, run::list).await?))
}

/// Opens a move from an old shop. One is open at a time. Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/moves",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdempotencyHeader),
    request_body = NewMove,
    responses(
        (status = 201, body = Move),
        (status = 409, description = "move_open", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_address, invalid_way", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_move(
    staff: TenantStaff,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    let input: NewMove = parse_json(&body)?;
    let actor = staff.user.user_id.clone();
    create_idempotent(
        &s,
        staff.tenant_id,
        &headers,
        "POST /admin/v1/moves",
        &input,
        async |tx| run::create(tx, &actor, &input).await,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/admin/v1/moves/{id}",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Move),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_move(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Move>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let got = in_tx(&s, staff.tenant_id, async |tx| run::get(tx, id).await);
    Ok(Json(got.await?))
}

/// Where to upload a file of the old shop (`products`, `orders`, ...). Replaces an earlier one.
#[utoipa::path(
    post,
    path = "/admin/v1/moves/{id}/files/{kind}",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam, ("kind" = String, Path, example = "products")),
    request_body = NewFile,
    responses(
        (status = 200, body = FileUpload),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "move_busy", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "file_too_large, invalid_filename", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn upload_move_file(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<(Uuid, String)>, PathRejection>,
    body: Bytes,
) -> Result<Json<FileUpload>, Error> {
    staff.require(Role::Admin)?;
    let (id, kind) = file_path(path)?;
    let input: NewFile = parse_json(&body)?;
    let storage = s.storage.clone();
    let done = in_tx(&s, staff.tenant_id, async |tx| {
        run::upload(tx, &storage, id, &kind, &input).await
    });
    Ok(Json(done.await?))
}

#[utoipa::path(
    delete,
    path = "/admin/v1/moves/{id}/files/{kind}",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam, ("kind" = String, Path, example = "products")),
    responses(
        (status = 200, body = Move),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "move_busy", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn remove_move_file(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<(Uuid, String)>, PathRejection>,
) -> Result<Json<Move>, Error> {
    staff.require(Role::Admin)?;
    let (id, kind) = file_path(path)?;
    let done = in_tx(&s, staff.tenant_id, async |tx| {
        run::remove_file(tx, id, &kind).await
    });
    Ok(Json(done.await?))
}

/// Recognizes the columns of an uploaded file; `columns` matches those that were not.
#[utoipa::path(
    post,
    path = "/admin/v1/moves/{id}/files/{kind}/check",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam, ("kind" = String, Path, example = "products")),
    request_body = FileCheck,
    responses(
        (status = 200, body = Move),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "move_busy, upload_missing", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "file_is_spreadsheet, file_is_web_page, file_must_be_csv, file_is_empty, file_has_no_header, file_too_large", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn check_move_file(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<(Uuid, String)>, PathRejection>,
    body: Bytes,
) -> Result<Json<Move>, Error> {
    staff.require(Role::Admin)?;
    let (id, kind) = file_path(path)?;
    let input: FileCheck = parse_json(&body)?;
    let storage = s.storage.clone();
    let done = in_tx(&s, staff.tenant_id, async |tx| {
        run::check(tx, &storage, id, &kind, &input).await
    });
    Ok(Json(done.await?))
}

/// Stores the keys of a connection or the permanent links of files, sealed. No answer ever holds
/// them. They are deleted when the move ends, at the latest after 30 days.
#[utoipa::path(
    put,
    path = "/admin/v1/moves/{id}/access",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = Access,
    responses(
        (status = 200, body = Move),
        (status = 409, description = "move_busy", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_access, invalid_link", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn set_move_access(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Move>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let input: Access = parse_json(&body)?;
    let secrets = s.secrets.as_ref().ok_or(Error::NotConfigured {
        code: "secrets_not_configured",
    })?;
    let actor = &staff.user.user_id;
    let done = in_tx(&s, staff.tenant_id, async |tx| {
        run::set_access(tx, secrets, &s.fetch, actor, id, &input).await
    });
    Ok(Json(done.await?))
}

/// Asks the connected old shop who it is, what its key may not read and where its stock is.
#[utoipa::path(
    get,
    path = "/admin/v1/moves/{id}/old-shop",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Connected),
        (status = 409, description = "nothing_to_read, shop_asks_to_wait", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "key_refused, shop_blocks_us or the reason the old shop gives", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_old_shop(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Connected>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let secrets = s.secrets.as_ref().ok_or(Error::NotConfigured {
        code: "secrets_not_configured",
    })?;
    let keys = in_tx(&s, staff.tenant_id, async |tx| {
        run::keys(tx, secrets, id).await
    });
    let (platform, access) = keys.await?;
    let shop = source::connected(platform, s.fetch.clone(), &s.shopify_url, &access);
    Ok(Json(shop.await.map_err(run::refusal)?))
}

/// Reads the old shop in the background. Nothing in this shop changes; the report says what
/// writing will do.
#[utoipa::path(
    post,
    path = "/admin/v1/moves/{id}/read",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = Parts,
    responses(
        (status = 202, body = Move),
        (status = 409, description = "move_busy, nothing_to_read, columns_missing", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn read_move(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<(StatusCode, Json<Move>), Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let input: Parts = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let done = in_tx(&s, staff.tenant_id, async |tx| {
        run::read(tx, actor, id, &input).await
    });
    Ok((StatusCode::ACCEPTED, Json(done.await?)))
}

/// Writes what was read, in the background. No email, webhook, flow or invoice comes of it.
#[utoipa::path(
    post,
    path = "/admin/v1/moves/{id}/write",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 202, body = Move),
        (status = 409, description = "move_not_ready, no_price_fits", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn write_move(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<(StatusCode, Json<Move>), Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let actor = &staff.user.user_id;
    let done = in_tx(&s, staff.tenant_id, async |tx| {
        run::write(tx, actor, id).await
    });
    Ok((StatusCode::ACCEPTED, Json(done.await?)))
}

/// Goes on with a move that stopped, where it stopped.
#[utoipa::path(
    post,
    path = "/admin/v1/moves/{id}/resume",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 202, body = Move),
        (status = 409, description = "move_not_failed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn resume_move(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<(StatusCode, Json<Move>), Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let actor = &staff.user.user_id;
    let done = in_tx(&s, staff.tenant_id, async |tx| {
        run::resume(tx, actor, id).await
    });
    Ok((StatusCode::ACCEPTED, Json(done.await?)))
}

/// Ends an open move and deletes its keys and files. What it wrote stays.
#[utoipa::path(
    post,
    path = "/admin/v1/moves/{id}/cancel",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Move),
        (status = 409, description = "move_ended", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn cancel_move(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Move>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let actor = &staff.user.user_id;
    let done = in_tx(&s, staff.tenant_id, async |tx| {
        run::cancel(tx, actor, id).await
    });
    Ok(Json(done.await?))
}

/// Tries the pictures again that could not be copied.
#[utoipa::path(
    post,
    path = "/admin/v1/moves/{id}/pictures/retry",
    tag = "moving",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 202, body = Move),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn retry_move_pictures(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<(StatusCode, Json<Move>), Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let actor = &staff.user.user_id;
    let done = in_tx(&s, staff.tenant_id, async |tx| {
        run::retry_pictures(tx, actor, id).await
    });
    Ok((StatusCode::ACCEPTED, Json(done.await?)))
}
