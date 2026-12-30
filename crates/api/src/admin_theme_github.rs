use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use commerce::tenancy::Role;
use commerce::themes::github::{self, Github, NewConnection, Returned};
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::admin::{TenantHeader, in_tx, parse_json};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(
            get_theme_github,
            connect_theme_github,
            disconnect_theme_github
        ))
        .routes(routes!(start_theme_github))
        .routes(routes!(return_from_github))
        .routes(routes!(sync_theme_github))
}

fn app(s: &AppState) -> Result<&Github, Error> {
    s.github.as_ref().ok_or(Error::NotFound)
}

/// The repository with the code of the theme, and how the last reading of its branch went.
#[utoipa::path(
    get,
    path = "/admin/v1/themes/github",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = github::State),
        (status = 404, description = "this installation has no GitHub App", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_theme_github(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<github::State>, Error> {
    let app = app(&s)?;
    let view = in_tx(&s, staff.tenant_id, async |tx| github::view(tx, app).await);
    Ok(Json(view.await?))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ThemeGithubStart {
    /// Go where one chooses which repositories the app may see, instead of only signing in.
    #[serde(default)]
    pub choose_repositories: bool,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ThemeGithubAddress {
    /// At GitHub; good once, for 30 minutes and for this person only.
    pub url: String,
}

/// The way to GitHub. GitHub sends the browser back to `/themes/github/return` of the admin.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/github/start",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = ThemeGithubStart,
    responses(
        (status = 200, body = ThemeGithubAddress),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn start_theme_github(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<ThemeGithubAddress>, Error> {
    staff.require(Role::Admin)?;
    let app = app(&s)?;
    let input: ThemeGithubStart = parse_json(&body)?;
    let url = in_tx(&s, staff.tenant_id, async |tx| {
        github::start(tx, app, &staff.user.user_id, input.choose_repositories).await
    });
    Ok(Json(ThemeGithubAddress { url: url.await? }))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ThemeGithubReturn {
    pub state: String,
    pub code: String,
}

/// What GitHub put into the address of the way back. The answer has the repositories this person
/// can push to and that let the app in.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/github/return",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = ThemeGithubReturn,
    responses(
        (status = 200, body = Returned),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "theme_github_start_again | theme_github_no_access | theme_github_busy | theme_github_unreachable | theme_github_platform_key", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn return_from_github(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<Returned>, Error> {
    staff.require(Role::Admin)?;
    let app = app(&s)?;
    let input: ThemeGithubReturn = parse_json(&body)?;
    let (tenant, person) = (staff.tenant_id, &staff.user.user_id);
    let found = github::returned(&s.db, app, tenant, person, &input.state, &input.code);
    Ok(Json(found.await?))
}

/// Connects a repository and a branch, in place of the present ones. A repository without a theme
/// gets the live one as its first commit; otherwise the branch is read as a new version. Nothing
/// is published.
#[utoipa::path(
    put,
    path = "/admin/v1/themes/github",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = NewConnection,
    responses(
        (status = 200, body = github::State),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, description = "not a repository GitHub showed to this person", body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "theme_github_start_again | theme_github_no_access | theme_github_busy | theme_github_unreachable | theme_github_platform_key", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "theme_github_no_branch", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn connect_theme_github(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<github::State>, Error> {
    staff.require(Role::Admin)?;
    let app = app(&s)?;
    let input: NewConnection = parse_json(&body)?;
    let (tenant, person) = (staff.tenant_id, &staff.user.user_id);
    let view = github::connect(&s.db, app, tenant, person, &input);
    Ok(Json(view.await?))
}

/// Reads the branch now.
#[utoipa::path(
    post,
    path = "/admin/v1/themes/github/sync",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 202, body = github::State),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn sync_theme_github(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<(StatusCode, Json<github::State>), Error> {
    staff.require(Role::Admin)?;
    let app = app(&s)?;
    let view = in_tx(&s, staff.tenant_id, async |tx| {
        github::sync_now(tx, app).await
    });
    Ok((StatusCode::ACCEPTED, Json(view.await?)))
}

/// Ends the connection. The repository and the versions made from it stay.
#[utoipa::path(
    delete,
    path = "/admin/v1/themes/github",
    tag = "themes",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 204),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn disconnect_theme_github(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<StatusCode, Error> {
    staff.require(Role::Admin)?;
    app(&s)?;
    in_tx(&s, staff.tenant_id, async |tx| {
        github::disconnect(tx, &staff.user.user_id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
