use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use commerce::search_console::{self, SearchConsole};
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
    OpenApiRouter::new().routes(routes!(
        get_search_console,
        connect_search_console,
        disconnect_search_console
    ))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct SearchConsoleInput {
    /// `sc-domain:shop.example`, `https://www.shop.example/`, or just the domain.
    pub property: String,
}

fn google(s: &AppState) -> Result<&SearchConsole, Error> {
    s.search_console.as_ref().ok_or(Error::NotFound)
}

/// The connection to Google Search Console and the pages that stand just below the first results.
#[utoipa::path(
    get,
    path = "/admin/v1/search-console",
    tag = "search-console",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = search_console::State),
        (status = 404, description = "this installation has no account at Google", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_search_console(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<search_console::State>, Error> {
    let google = google(&s)?;
    let view = in_tx(&s, staff.tenant_id, async |tx| {
        search_console::view(tx, google).await
    });
    Ok(Json(view.await?))
}

/// Checks a property with Google and connects it. Another property than the present one deletes
/// what was read before; the same one is checked again and read now.
#[utoipa::path(
    put,
    path = "/admin/v1/search-console",
    tag = "search-console",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = SearchConsoleInput,
    responses(
        (status = 200, body = search_console::State),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "search_console_no_access | search_console_property_taken | search_console_changed | search_console_busy | search_console_unreachable | search_console_platform_key", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_search_console_property | search_console_not_covered", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn connect_search_console(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<search_console::State>, Error> {
    staff.require(Role::Admin)?;
    let google = google(&s)?;
    let input: SearchConsoleInput = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let view = search_console::connect(&s.db, google, staff.tenant_id, actor, &input.property);
    Ok(Json(view.await?))
}

/// Disconnects the property and deletes everything read from it.
#[utoipa::path(
    delete,
    path = "/admin/v1/search-console",
    tag = "search-console",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 204),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn disconnect_search_console(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<StatusCode, Error> {
    staff.require(Role::Admin)?;
    google(&s)?;
    in_tx(&s, staff.tenant_id, async |tx| {
        search_console::disconnect(tx, &staff.user.user_id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
