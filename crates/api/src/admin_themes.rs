//! Themes Admin API (WP23, spec §8.3, §12.3, A6, A9, A21): tenant theme revisions, the check
//! report, previews, publish and rollback.
//!
//! Staff may look and preview; creating revisions and downloading sources needs Admin;
//! publishing (and rolling back) needs Admin with a login at most 15 minutes old (A9).
//!
//! AI theme edits (WP24): Admin starts, cancels, accepts or discards a run; staff may follow
//! it. An AI revision is publishable only after its run was accepted.

use axum::Json;
use axum::body::{Body, Bytes};
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use commerce::media::encode;
use commerce::tenancy::Role;
use commerce::themes::ai_edit::{
    self, NewRun, RevisionDiff, RunDetail, RunSummary, Uploaded, pictures,
};
use commerce::themes::direct::{self, DirectChange, PublishedChange};
use commerce::themes::wish::{self, NewWish, WishAnswer};
use commerce::themes::{
    self, CodeCheck, CodeFileContent, ComponentLibrary, Download, FileChange, NewCodeVersion,
    PresetGallery, PreviewLink, RevisionDetail, RevisionSummary, ThemeCode, ThemeKeys,
};
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{
    IdParam, IdempotencyHeader, TenantHeader, create_idempotent, in_tx, parse_json, path_id,
    query_params,
};
use crate::auth::{Caller, TenantStaff};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_revisions))
        .routes(routes!(get_revision))
        .routes(routes!(fork))
        .routes(routes!(reset))
        .routes(routes!(list_presets))
        .routes(routes!(switch_preset))
        .routes(routes!(component_library))
        .routes(routes!(add_components))
        .routes(routes!(upload))
        .routes(routes!(source))
        .routes(routes!(theme_code, save_theme_code))
        .routes(routes!(theme_code_file))
        .routes(routes!(check_theme_code))
        .routes(routes!(preview))
        .routes(routes!(publish))
        .routes(routes!(revision_diff))
        .routes(routes!(list_runs, start_run))
        .routes(routes!(ask_for_change))
        .routes(routes!(publish_direct_change))
        .routes(routes!(undo_direct_change))
        .routes(routes!(upload_picture))
        .routes(routes!(get_run))
        .routes(routes!(cancel_run))
        .routes(routes!(accept_run))
        .routes(routes!(discard_run))
}

pub(crate) fn keys(s: &AppState) -> Result<&ThemeKeys, Error> {
    s.themes
        .as_ref()
        .ok_or_else(|| Error::Unavailable("theme builder is not configured (THEME_SECRET)".into()))
}

#[derive(Serialize, ToSchema)]
pub struct RevisionList {
    pub items: Vec<RevisionSummary>,
}

/// Revisions, newest first (at most 100), with the active one marked.
#[utoipa::path(
    get,
    path = "/admin/v1/themes/revisions",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:read"])),
    params(TenantHeader),
    responses((status = 200, body = RevisionList))
)]
async fn list_revisions(
    caller: Caller,
    State(s): State<AppState>,
) -> Result<Json<RevisionList>, Error> {
    let items = in_tx(&s, caller.tenant_id, async |tx| themes::list(tx).await).await?;
    Ok(Json(RevisionList { items }))
}

/// One revision with its check report (budget numbers, axe, smoke, failures), design tokens
/// and screenshots (presigned, 5 minutes).
#[utoipa::path(
    get,
    path = "/admin/v1/themes/revisions/{id}",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = RevisionDetail),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_revision(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<RevisionDetail>, Error> {
    let id = path_id(id)?;
    let storage = s.storage.clone();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            themes::detail(tx, &storage, &s.public_urls, id, Utc::now()).await
        })
        .await?,
    ))
}

/// Forks the default theme into a tenant-owned source revision and queues its build.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/revisions/fork",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:write"])),
    params(TenantHeader),
    responses(
        (status = 201, body = RevisionSummary),
        (status = 409, description = "builds_in_progress | default_source_missing", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn fork(caller: Caller, State(s): State<AppState>) -> Result<Response, Error> {
    caller.require(Role::Admin)?;
    let (storage, actor) = (s.storage.clone(), caller.actor().to_owned());
    let rev = in_tx(&s, caller.tenant_id, async |tx| {
        themes::fork(tx, &storage, &actor).await
    })
    .await?;
    Ok((StatusCode::CREATED, Json(rev)).into_response())
}

/// A new revision from the latest default theme with the shop's current design tokens.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/revisions/reset",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:write"])),
    params(TenantHeader),
    responses(
        (status = 201, body = RevisionSummary),
        (status = 409, description = "builds_in_progress | default_source_missing", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn reset(caller: Caller, State(s): State<AppState>) -> Result<Response, Error> {
    caller.require(Role::Admin)?;
    let (storage, actor) = (s.storage.clone(), caller.actor().to_owned());
    let rev = in_tx(&s, caller.tenant_id, async |tx| {
        themes::reset(tx, &storage, &actor).await
    })
    .await?;
    Ok((StatusCode::CREATED, Json(rev)).into_response())
}

/// The presets of the live theme, with a picture of each (presigned, 5 minutes).
#[utoipa::path(
    get,
    path = "/admin/v1/themes/presets",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:read"])),
    params(TenantHeader),
    responses((status = 200, body = PresetGallery))
)]
async fn list_presets(
    caller: Caller,
    State(s): State<AppState>,
) -> Result<Json<PresetGallery>, Error> {
    let storage = s.storage.clone();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            themes::preset_gallery(tx, &storage).await
        })
        .await?,
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SwitchPreset {
    /// `key` of a preset in the gallery.
    pub preset: String,
}

/// A new revision of the live theme with another preset. The shop's own look, texts and code
/// changes stay; `left_out` of the revision names those the preset cannot show.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/revisions/preset",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:write"])),
    params(TenantHeader),
    request_body = SwitchPreset,
    responses(
        (status = 201, body = RevisionSummary),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "builds_in_progress | no_presets | preset_in_use", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn switch_preset(
    caller: Caller,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    caller.require(Role::Admin)?;
    let input: SwitchPreset = parse_json(&body)?;
    let (storage, actor) = (s.storage.clone(), caller.actor().to_owned());
    let rev = in_tx(&s, caller.tenant_id, async |tx| {
        themes::switch_preset(tx, &storage, &actor, &input.preset, &serde_json::json!({})).await
    })
    .await?;
    Ok((StatusCode::CREATED, Json(rev)).into_response())
}

async fn large(body: Body) -> Result<Bytes, Error> {
    axum::body::to_bytes(body, themes::archive::MAX_UPLOAD_BYTES)
        .await
        .map_err(|_| Error::PayloadTooLarge)
}

/// Which components of the live theme are ready-made ones, and which ready-made ones it lacks.
#[utoipa::path(
    get,
    path = "/admin/v1/themes/components",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:read"])),
    params(TenantHeader),
    responses((status = 200, body = ComponentLibrary))
)]
async fn component_library(
    caller: Caller,
    State(s): State<AppState>,
) -> Result<Json<ComponentLibrary>, Error> {
    let library = in_tx(&s, caller.tenant_id, async |tx| {
        themes::component_library(tx).await
    });
    Ok(Json(library.await?))
}

/// A new revision of the shop's own theme with the ready-made components it lacks. Files are only
/// added, and nothing changes in the shop until the revision is published.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/revisions/components",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:write"])),
    params(TenantHeader),
    responses(
        (status = 201, body = RevisionSummary),
        (status = 409, description = "builds_in_progress | no_new_components | default_source_missing", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn add_components(caller: Caller, State(s): State<AppState>) -> Result<Response, Error> {
    caller.require(Role::Admin)?;
    let (storage, actor) = (s.storage.clone(), caller.actor().to_owned());
    let rev = in_tx(&s, caller.tenant_id, async |tx| {
        themes::add_components(tx, &storage, &actor).await
    })
    .await?;
    Ok((StatusCode::CREATED, Json(rev)).into_response())
}

/// Uploads a theme source archive (`.tar.gz`, at most 20 MB, expanded at most 50 MB) for power
/// users. Structural problems (symlinks, `..`, absolute paths, files outside `src/`,
/// `public/`, `checks/`, oversize) are refused with every reason listed (A6); contract
/// violations (dependencies, foreign fetch, ...) fail the build's gates with reasons.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/revisions/upload",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:write"])),
    params(TenantHeader),
    request_body(content = Vec<u8>, content_type = "application/gzip"),
    responses(
        (status = 201, body = RevisionSummary),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 413, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_archive (detail: one reason per line)", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn upload(caller: Caller, State(s): State<AppState>, body: Body) -> Result<Response, Error> {
    caller.require(Role::Admin)?;
    let gz = large(body).await?;
    let (storage, actor) = (s.storage.clone(), caller.actor().to_owned());
    let rev = in_tx(&s, caller.tenant_id, async |tx| {
        themes::upload(tx, &storage, &actor, &gz).await
    })
    .await?;
    Ok((StatusCode::CREATED, Json(rev)).into_response())
}

/// A presigned download (5 minutes) of a revision's source archive.
#[utoipa::path(
    get,
    path = "/admin/v1/themes/revisions/{id}/source",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Download),
        (status = 404, description = "no such revision, or it follows the default theme", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn source(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Download>, Error> {
    caller.require(Role::Admin)?;
    let id = path_id(id)?;
    let storage = s.storage.clone();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            themes::source_download(tx, &storage, id).await
        })
        .await?,
    ))
}

/// The files of a revision with their text, for the code editor (Admin).
#[utoipa::path(
    get,
    path = "/admin/v1/themes/revisions/{id}/code",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = ThemeCode),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "ai_run_not_accepted", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn theme_code(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<ThemeCode>, Error> {
    caller.require(Role::Admin)?;
    let id = path_id(id)?;
    let storage = s.storage.clone();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            themes::theme_code(tx, &storage, id).await
        })
        .await?,
    ))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(deny_unknown_fields)]
struct FileQuery {
    /// Path of a file from the list, e.g. `public/favicon.svg`.
    path: String,
}

/// One file of a revision as base64, for those the list has no text of (Admin).
#[utoipa::path(
    get,
    path = "/admin/v1/themes/revisions/{id}/code/file",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:read"])),
    params(TenantHeader, IdParam, FileQuery),
    responses(
        (status = 200, body = CodeFileContent),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn theme_code_file(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    q: Result<Query<FileQuery>, QueryRejection>,
) -> Result<Json<CodeFileContent>, Error> {
    caller.require(Role::Admin)?;
    let id = path_id(id)?;
    let q = query_params(q)?;
    let storage = s.storage.clone();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            themes::code_file(tx, &storage, id, &q.path).await
        })
        .await?,
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckThemeCode {
    pub files: Vec<FileChange>,
}

/// Checks changes of a revision's files without saving them: the contract lint and the types,
/// with the file and line of each problem (Admin, one check of a shop at a time).
#[utoipa::path(
    post,
    path = "/admin/v1/themes/revisions/{id}/code/check",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:write"])),
    params(TenantHeader, IdParam),
    request_body = CheckThemeCode,
    responses(
        (status = 200, body = CodeCheck),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "check_in_progress | ai_run_not_accepted", body = platform::Problem, content_type = "application/problem+json"),
        (status = 413, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_files (detail: one reason per line)", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn check_theme_code(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Body,
) -> Result<Json<CodeCheck>, Error> {
    caller.require(Role::Admin)?;
    let id = path_id(id)?;
    let input: CheckThemeCode = parse_json(&large(body).await?)?;
    let builder = s
        .theme_builder
        .as_ref()
        .ok_or_else(|| Error::Unavailable("THEME_BUILDER_URL is not configured".into()))?;
    let storage = s.storage.clone();
    let source = in_tx(&s, caller.tenant_id, async |tx| {
        themes::changed_source(tx, &storage, id, input.files).await
    })
    .await?;
    Ok(Json(
        themes::check_code(builder, caller.tenant_id, source).await?,
    ))
}

/// A new revision from changes of this revision's files, and its build (Admin). The shop stays
/// as it is until a revision is published.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/revisions/{id}/code",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:write"])),
    params(TenantHeader, IdParam, IdempotencyHeader),
    request_body = NewCodeVersion,
    responses(
        (status = 201, body = RevisionSummary),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "theme_changed | builds_in_progress | ai_run_not_accepted | idempotency_conflict", body = platform::Problem, content_type = "application/problem+json"),
        (status = 413, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_files (detail: one reason per line) | nothing_changed | theme_too_large (field: the size in bytes)", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn save_theme_code(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, Error> {
    caller.require(Role::Admin)?;
    let id = path_id(id)?;
    let input: NewCodeVersion = parse_json(&large(body).await?)?;
    let (storage, actor) = (s.storage.clone(), caller.actor().to_owned());
    let operation = format!("themes.save_code:{id}");
    create_idempotent(
        &s,
        caller.tenant_id,
        &headers,
        &operation,
        &input,
        async |tx| themes::save_code(tx, &storage, &actor, id, input.clone()).await,
    )
    .await
}

/// A preview link for a built revision: `preview-<n>--<shop>` with an HMAC token bound to the
/// tenant, the revision and a 1-hour expiry (A21). Never cached, `noindex`, no checkout.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/revisions/{id}/preview",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = PreviewLink),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "not_built | no_domain", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn preview(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<PreviewLink>, Error> {
    let id = path_id(id)?;
    let keys = keys(&s)?.clone();
    let urls = s.public_urls.clone();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            themes::preview_link(tx, &keys, &urls, id, Utc::now()).await
        })
        .await?,
    ))
}

/// Publishes a revision that passed the checks, or rolls back to an earlier published one:
/// the active pointer moves atomically, then the edge is purged (Admin, login at most 15
/// minutes old, audited).
#[utoipa::path(
    post,
    path = "/admin/v1/themes/revisions/{id}/publish",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = RevisionSummary),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "not_publishable | ai_run_not_accepted | preset_outdated", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn publish(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<RevisionSummary>, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let id = path_id(id)?;
    let actor = staff.user.user_id.clone();
    let rev = in_tx(&s, staff.tenant_id, async |tx| {
        themes::publish(tx, &actor, id).await
    })
    .await?;
    s.edge.tenant(staff.tenant_id).await;
    Ok(Json(rev))
}

/// What a revision changed compared to its parent: a unified diff of the sources.
#[utoipa::path(
    get,
    path = "/admin/v1/themes/revisions/{id}/diff",
    tag = "themes",
    security(("staff_jwt" = []), ("api_key" = ["themes:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = RevisionDiff),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn revision_diff(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<RevisionDiff>, Error> {
    let id = path_id(id)?;
    let storage = s.storage.clone();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            ai_edit::revision_diff(tx, &storage, id).await
        })
        .await?,
    ))
}

#[derive(Serialize, ToSchema)]
#[schema(as = AiThemeRunList)]
pub struct RunList {
    pub items: Vec<RunSummary>,
    /// `anthropic`, `fake` (the scripted demo agent, no key configured) or `disabled`.
    pub provider: String,
}

/// AI theme edits, newest first (at most 50).
#[utoipa::path(
    get,
    path = "/admin/v1/themes/ai-runs",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = RunList))
)]
async fn list_runs(staff: TenantStaff, State(s): State<AppState>) -> Result<Json<RunList>, Error> {
    let items = in_tx(&s, staff.tenant_id, async |tx| ai_edit::list(tx).await).await?;
    Ok(Json(RunList {
        items,
        provider: s.ai.provider().into(),
    }))
}

/// Starts an AI theme edit from a prompt (a job): the agent edits a copy of the base revision
/// (default: the active one), writes a functional check and runs the builder's gates, with at
/// most 25 turns and 3 repairs. With `continues_run_id` it continues an earlier edit. Poll
/// `GET /themes/ai-runs/{id}`.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/ai-runs",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = NewRun,
    responses(
        (status = 202, body = RunSummary),
        (status = 402, description = "ai_quota_exceeded", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "ai_run_in_progress | base_not_validated | ai_run_not_accepted", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn start_run(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    let input: NewRun = parse_json(&body)?;
    let (storage, actor) = (s.storage.clone(), staff.user.user_id.clone());
    let run = in_tx(&s, staff.tenant_id, async |tx| {
        ai_edit::start(tx, &storage, &s.ai, &actor, &input).await
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(run)).into_response())
}

/// Whether a wish is a colour, a font, corners or a given text of the home page, which need no AI
/// edit of the theme (Admin). A small model sorts it, which counts towards the monthly allowance.
/// It changes nothing: publish the answer with `POST /themes/direct-changes`.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/ai-wishes",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = NewWish,
    responses(
        (status = 200, body = WishAnswer),
        (status = 402, description = "ai_quota_exceeded", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "shop_changed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_body | invalid_prompt", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn ask_for_change(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<WishAnswer>, Error> {
    staff.require(Role::Admin)?;
    let input: NewWish = parse_json(&body)?;
    let actor = &staff.user.user_id;
    Ok(Json(
        wish::answer(&s.db, &s.storage, &s.ai, staff.tenant_id, actor, &input).await?,
    ))
}

/// Makes the values and texts live together or not at all, then purges the shop's pages (Admin).
/// A shop that changed after the change was made refuses it. An unpublished home page stays as
/// it is.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/direct-changes",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = DirectChange,
    responses(
        (status = 200, body = PublishedChange),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "shop_changed, theme_test_running, hero_test_running, home_test_running, no_look", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_body, invalid_look, unreadable_look, invalid_home, nothing_to_publish", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn publish_direct_change(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<PublishedChange>, Error> {
    staff.require(Role::Admin)?;
    let input: DirectChange = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let made = in_tx(&s, staff.tenant_id, async |tx| {
        direct::publish(tx, actor, &input).await
    })
    .await?;
    s.edge.tenant(staff.tenant_id).await;
    Ok(Json(made))
}

/// Takes one published change back, exactly to what was live before it, then purges the shop's
/// pages (Admin). Refused when another theme, look or home page is live by now.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/direct-changes/undo",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = PublishedChange,
    responses(
        (status = 204),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "shop_changed, theme_test_running, hero_test_running, home_test_running, no_look", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_body", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn undo_direct_change(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<StatusCode, Error> {
    staff.require(Role::Admin)?;
    let made: PublishedChange = parse_json(&body)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        direct::undo(tx, actor, &made).await
    })
    .await?;
    s.edge.tenant(staff.tenant_id).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Uploads a reference picture for an AI theme edit (JPEG, PNG, WebP or GIF, at most 20 MB); a
/// request then names it by its id. It is stored without metadata, is no media asset, and is
/// deleted after 7 days.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/ai-pictures",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body(content = Vec<u8>, content_type = "application/octet-stream"),
    responses(
        (status = 201, body = Uploaded),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 413, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "unsupported_type | image_too_large | corrupt_image", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn upload_picture(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Body,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    let bytes = axum::body::to_bytes(body, encode::MAX_BYTES as usize)
        .await
        .map_err(|_| Error::PayloadTooLarge)?;
    let uploaded = pictures::upload(&s.storage, staff.tenant_id, bytes.into()).await?;
    Ok((StatusCode::CREATED, Json(uploaded)).into_response())
}

/// One AI theme edit: progress (tool steps, turns, checks), the agent's summary, the diff
/// against the base revision and the last check report.
#[utoipa::path(
    get,
    path = "/admin/v1/themes/ai-runs/{id}",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = RunDetail),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_run(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<RunDetail>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            ai_edit::detail(tx, id).await
        })
        .await?,
    ))
}

/// Cancels a queued run at once, a running one at its next step.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/ai-runs/{id}/cancel",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = RunSummary),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "invalid_transition", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn cancel_run(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<RunSummary>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let actor = staff.user.user_id.clone();
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            ai_edit::cancel(tx, &actor, id).await
        })
        .await?,
    ))
}

/// Accepts a succeeded run after review: its final revision may then be previewed and
/// published like any other (publishing still needs a fresh login).
#[utoipa::path(
    post,
    path = "/admin/v1/themes/ai-runs/{id}/accept",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = RunSummary),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "invalid_transition | revision_not_ready", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn accept_run(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<RunSummary>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let actor = staff.user.user_id.clone();
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            ai_edit::accept(tx, &actor, id).await
        })
        .await?,
    ))
}

/// Discards a succeeded run: its revisions stay unpublishable.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/ai-runs/{id}/discard",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = RunSummary),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "invalid_transition", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn discard_run(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<RunSummary>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let actor = staff.user.user_id.clone();
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            ai_edit::discard(tx, &actor, id).await
        })
        .await?,
    ))
}
