//! Apps: the catalog and installing (staff), registering an app (its developer), the review
//! (platform operator) and the code exchange that gives an installed app its key.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use commerce::apps::installs::{
    self, AppCatalog, AppConsent, AppPage, AppRedirect, TokenRequest, TokenResponse,
};
use commerce::apps::review::{self, AppDecision, AppSuspension, PlatformAppList};
use commerce::apps::{
    self, AppDraft, AppKeys, AppSecret, AppSecretRequest, MyApp, MyAppList, RegisteredApp,
};
use commerce::tenancy::Role;
use commerce::webhooks::Webhooks;
use platform::Error;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{IdParam, TenantHeader, in_tx, parse_json, path_id};
use crate::admin_platform::Superadmin;
use crate::auth::TenantStaff;

const NO_STORE: [(header::HeaderName, &str); 1] = [(header::CACHE_CONTROL, "no-store")];

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_apps))
        .routes(routes!(get_app))
        .routes(routes!(install_app, uninstall_app))
        .routes(routes!(list_my_apps, register_app))
        .routes(routes!(edit_app))
        .routes(routes!(submit_app))
        .routes(routes!(replace_app_secret))
        .routes(routes!(list_platform_apps))
        .routes(routes!(decide_app))
        .routes(routes!(suspend_app))
        .routes(routes!(exchange_code))
}

fn hooks(s: &AppState) -> Result<&Webhooks, Error> {
    s.webhooks
        .as_ref()
        .ok_or_else(|| Error::Unavailable("SECRETS_KEY is not configured".into()))
}

fn slug(path: Result<Path<String>, PathRejection>) -> Result<String, Error> {
    path.map(|Path(slug)| slug).map_err(|_| Error::NotFound)
}

/// Apps this shop has or can install, installed first, and the platform's own integrations with
/// their state. Carriers and payment methods are in `GET /admin/v1/modules`.
#[utoipa::path(
    get,
    path = "/admin/v1/apps",
    tag = "apps",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = AppCatalog),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_apps(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<AppCatalog>, Error> {
    let search_console = s.search_console.is_some();
    let catalog = in_tx(&s, staff.tenant_id, async |tx| {
        installs::catalog(tx, search_console).await
    });
    Ok(Json(catalog.await?))
}

/// One app: what it asks for now and what this shop agreed to.
#[utoipa::path(
    get,
    path = "/admin/v1/apps/{slug}",
    tag = "apps",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("slug" = String, Path, description = "The app's `slug`")),
    responses(
        (status = 200, body = AppPage),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_app(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<Json<AppPage>, Error> {
    let slug = slug(path)?;
    let page = in_tx(&s, staff.tenant_id, async |tx| {
        installs::page(tx, &slug).await
    });
    Ok(Json(page.await?))
}

/// Agrees to what the app asks for. The browser then goes to `url`, where the app picks up its
/// key. On an installed app it agrees to the app's new version, or connects it again.
#[utoipa::path(
    post,
    path = "/admin/v1/apps/{slug}/installation",
    tag = "apps",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("slug" = String, Path, description = "The app's `slug`")),
    request_body = AppConsent,
    responses(
        (status = 200, body = AppRedirect),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "app_changed, app_suspended", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn install_app(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<String>, PathRejection>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let slug = slug(path)?;
    let consent: AppConsent = parse_json(&body)?;
    let next: AppRedirect = in_tx(&s, staff.tenant_id, async |tx| {
        installs::install(tx, &staff.user.user_id, &slug, &consent).await
    })
    .await?;
    Ok((NO_STORE, Json(next)).into_response())
}

/// Ends the app's access at once and tells the app.
#[utoipa::path(
    delete,
    path = "/admin/v1/apps/{slug}/installation",
    tag = "apps",
    security(("staff_jwt" = [])),
    params(TenantHeader, ("slug" = String, Path, description = "The app's `slug`")),
    responses(
        (status = 204, description = "Done"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn uninstall_app(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<String>, PathRejection>,
) -> Result<StatusCode, Error> {
    staff.require(Role::Admin)?;
    let slug = slug(path)?;
    in_tx(&s, staff.tenant_id, async |tx| {
        installs::uninstall(tx, &staff.user.user_id, &slug).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Apps this shop registered, newest first.
#[utoipa::path(
    get,
    path = "/admin/v1/my-apps",
    tag = "apps",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = MyAppList),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_my_apps(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<MyAppList>, Error> {
    staff.require(Role::Admin)?;
    Ok(Json(in_tx(&s, staff.tenant_id, apps::my_apps).await?))
}

/// Registers an app. It works in this shop only until the platform puts it into the catalog.
/// Both secrets are in this response only.
#[utoipa::path(
    post,
    path = "/admin/v1/my-apps",
    tag = "apps",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = AppDraft,
    responses(
        (status = 201, body = RegisteredApp),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "too_many_apps", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn register_app(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let hooks = hooks(&s)?;
    let input: AppDraft = parse_json(&body)?;
    let app = in_tx(&s, staff.tenant_id, async |tx| {
        apps::register(tx, hooks, &staff.user.user_id, &input, AppKeys::random()).await
    })
    .await?;
    Ok((StatusCode::CREATED, NO_STORE, Json(app)).into_response())
}

/// Saves a new version of the app. Other shops see it after the platform approved it, and an
/// installed shop keeps what it agreed to until it agrees to the new version. A version that waited
/// for a decision has to be submitted again.
#[utoipa::path(
    put,
    path = "/admin/v1/my-apps/{id}",
    tag = "apps",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = AppDraft,
    responses(
        (status = 200, body = MyApp),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn edit_app(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<MyApp>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(path)?;
    let hooks = hooks(&s)?;
    let input: AppDraft = parse_json(&body)?;
    let app = in_tx(&s, staff.tenant_id, async |tx| {
        apps::edit(tx, hooks, &staff.user.user_id, id, &input).await
    });
    Ok(Json(app.await?))
}

/// Asks the platform to put the latest version into the catalog.
#[utoipa::path(
    post,
    path = "/admin/v1/my-apps/{id}/submit",
    tag = "apps",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = MyApp),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "app_already_submitted, app_suspended", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn submit_app(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<MyApp>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(path)?;
    let app = in_tx(&s, staff.tenant_id, async |tx| {
        apps::submit(tx, &staff.user.user_id, id).await
    });
    Ok(Json(app.await?))
}

/// A new secret, in this response only. The old one stops working at once.
#[utoipa::path(
    post,
    path = "/admin/v1/my-apps/{id}/secrets",
    tag = "apps",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = AppSecretRequest,
    responses(
        (status = 200, body = AppSecret),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn replace_app_secret(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let id = path_id(path)?;
    let hooks = hooks(&s)?;
    let AppSecretRequest { kind } = parse_json(&body)?;
    let secret: AppSecret = in_tx(&s, staff.tenant_id, async |tx| {
        apps::replace_secret(tx, hooks, &staff.user.user_id, id, kind).await
    })
    .await?;
    Ok((NO_STORE, Json(secret)).into_response())
}

/// Apps that wait for a decision, are in the catalog or are suspended.
#[utoipa::path(
    get,
    path = "/admin/v1/platform/apps",
    tag = "platform",
    security(("staff_jwt" = [])),
    responses(
        (status = 200, body = PlatformAppList),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_platform_apps(
    _admin: Superadmin,
    State(s): State<AppState>,
) -> Result<Json<PlatformAppList>, Error> {
    Ok(Json(review::list(&s.db).await?))
}

/// Puts the waiting version into the catalog, or sends it back with a reason.
#[utoipa::path(
    post,
    path = "/admin/v1/platform/apps/{id}/decision",
    tag = "platform",
    security(("staff_jwt" = [])),
    params(IdParam),
    request_body = AppDecision,
    responses(
        (status = 204, description = "Done"),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "app_changed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn decide_app(
    admin: Superadmin,
    State(s): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<StatusCode, Error> {
    admin.0.require_fresh_auth()?;
    let id = path_id(path)?;
    let decision: AppDecision = parse_json(&body)?;
    let home = review::home(&s.db, id).await?;
    in_tx(&s, home, async |tx| {
        review::decide(tx, &admin.0.user_id, id, &decision).await
    })
    .await?;
    tracing::info!(app = %id, list = decision.list, user = %admin.0.user_id, "app decided");
    Ok(StatusCode::NO_CONTENT)
}

/// Suspends an app everywhere: its keys and webhooks stop at once. Without a reason it works
/// again.
#[utoipa::path(
    put,
    path = "/admin/v1/platform/apps/{id}/suspension",
    tag = "platform",
    security(("staff_jwt" = [])),
    params(IdParam),
    request_body = AppSuspension,
    responses(
        (status = 204, description = "Done"),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn suspend_app(
    admin: Superadmin,
    State(s): State<AppState>,
    path: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<StatusCode, Error> {
    admin.0.require_fresh_auth()?;
    let id = path_id(path)?;
    let input: AppSuspension = parse_json(&body)?;
    let home = review::home(&s.db, id).await?;
    in_tx(&s, home, async |tx| review::suspend(tx, id, &input).await).await?;
    let suspended = input.reason.is_some();
    tracing::info!(app = %id, suspended, user = %admin.0.user_id, "app suspension changed");
    Ok(StatusCode::NO_CONTENT)
}

/// Exchanges the one-time code of a consent for the API key of that shop. Called by the server of
/// the app, never by a browser.
#[utoipa::path(
    post,
    path = "/oauth/token",
    tag = "apps",
    request_body(content = TokenRequest, content_type = "application/x-www-form-urlencoded"),
    responses(
        (status = 200, body = TokenResponse),
        (status = 400, description = "invalid_request, unsupported_grant_type, invalid_grant", body = platform::Problem, content_type = "application/problem+json"),
        (status = 401, description = "invalid_client", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, description = "app_suspended", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn exchange_code(State(s): State<AppState>, body: Bytes) -> Result<Response, Error> {
    let request: TokenRequest =
        serde_html_form::from_bytes(&body).map_err(|e| Error::BadRequest {
            code: "invalid_request",
            detail: e.to_string(),
        })?;
    let token: TokenResponse = installs::exchange(&s.db, &request).await?;
    Ok((NO_STORE, Json(token)).into_response())
}
