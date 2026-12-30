use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::Utc;
use commerce::content::Page;
use commerce::content::starts::{self, NewPage};
use commerce::home::pages::{self, PageEditor, PageVersion, PublishWhen};
use commerce::home::{HomeRevision, HomeSection, Shown};
use commerce::themes::{self, PreviewLink, ShopPage};
use platform::Error;
use platform::db::tenant_snapshot;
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
use crate::admin_home::{HomePreview, SavedDraft};
use crate::admin_themes::keys;
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(start_page))
        .routes(routes!(get_page_sections))
        .routes(routes!(save_page_draft, discard_page_draft))
        .routes(routes!(preview_page))
        .routes(routes!(publish_page))
        .routes(routes!(take_page_down))
        .routes(routes!(list_page_versions))
        .routes(routes!(restore_page_version))
}

/// Creates a content page that shoppers do not see yet, with the sections of a template as its
/// draft. Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/pages/from-template",
    tag = "content",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdempotencyHeader),
    request_body = NewPage,
    responses(
        (status = 201, body = Page),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn start_page(
    staff: TenantStaff,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: NewPage = parse_json(&body)?;
    let actor = staff.user.user_id.clone();
    let operation = "POST /admin/v1/pages/from-template";
    create_idempotent(
        &s,
        staff.tenant_id,
        &headers,
        operation,
        &input,
        async |tx| starts::create(tx, &actor, &input).await,
    )
    .await
}

/// The live sections of a content page and their draft, and what the draft lacks.
#[utoipa::path(
    get,
    path = "/admin/v1/pages/{id}/sections",
    tag = "content",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = PageEditor),
        (status = 404, description = "also for legal pages and posts, which have no sections", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_page_sections(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<PageEditor>, Error> {
    let id = path_id(id)?;
    let mut tx = tenant_snapshot(&s.db, staff.tenant_id).await?;
    let editor = pages::editor(&mut tx, &s.public_urls, Utc::now(), id).await?;
    Ok(Json(editor))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PageSections {
    /// In their order, at most 12. A hero can only be the first one.
    pub sections: Vec<HomeSection>,
    /// The `revision` the editor has read or saved last; if there is another draft by now, or a
    /// newer live version where there was no draft, nothing is saved. The draft keeps what it says
    /// about the live page. Left out = no check.
    pub revision: Option<HomeRevision>,
}

/// Saves the draft of the sections, which only a preview shows.
#[utoipa::path(
    put,
    path = "/admin/v1/pages/{id}/sections/draft",
    tag = "content",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = PageSections,
    responses(
        (status = 200, body = SavedDraft),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "home_draft_changed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_body, invalid_home, invalid_home_image, invalid_blocks, invalid_href, unknown_reference", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn save_page_draft(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<SavedDraft>, Error> {
    let page = path_id(id)?;
    let draft: PageSections = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let id = in_tx(&s, staff.tenant_id, async |tx| {
        pages::save_draft(tx, actor, page, draft.sections, draft.revision).await
    })
    .await?;
    Ok(Json(SavedDraft { id }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct PageDraftQuery {
    /// The `id` of the saved draft; another one stays.
    draft: Uuid,
}

/// Drops the draft; the live sections stay.
#[utoipa::path(
    delete,
    path = "/admin/v1/pages/{id}/sections/draft",
    tag = "content",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam, PageDraftQuery),
    responses(
        (status = 204),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "home_draft_changed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn discard_page_draft(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<PageDraftQuery>, QueryRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let PageDraftQuery { draft } = query_params(query)?;
    in_tx(&s, staff.tenant_id, async |tx| {
        pages::discard(tx, id, draft).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A preview link (1 hour) that shows the page with its draft in the live theme, also before the
/// page is published.
#[utoipa::path(
    post,
    path = "/admin/v1/pages/{id}/sections/preview",
    tag = "content",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = HomePreview,
    responses(
        (status = 200, body = PreviewLink),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "no_live_theme | no_domain", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn preview_page(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<PreviewLink>, Error> {
    let id = path_id(id)?;
    let input: HomePreview = parse_json(&body)?;
    let keys = keys(&s)?;
    let link = in_tx(&s, staff.tenant_id, async |tx| {
        let page = pages::content_page(tx, id).await?;
        let own = page.translations.iter().find(|t| t.locale == input.locale);
        let named = own.or(page.translations.first()).ok_or(Error::NotFound)?;
        let path = page.kind.path(&named.slug);
        let shown = if input.live {
            Shown::Live
        } else {
            Shown::DraftOrLive
        };
        let page = ShopPage {
            path: &path,
            locale: &input.locale,
            market: input.market,
        };
        themes::page_link(tx, keys, &s.public_urls, shown, page, Utc::now()).await
    })
    .await?;
    Ok(Json(link))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishPage {
    /// The `revision` of the editor. If the page has another draft, or if the live page is not the
    /// one the draft was made from, nothing is published.
    pub revision: HomeRevision,
    /// Left out = now, or the date the page already has.
    pub when: Option<PublishWhen>,
}

/// Puts the draft live, if nobody else has changed the page since, and the page in the shop.
#[utoipa::path(
    post,
    path = "/admin/v1/pages/{id}/sections/publish",
    tag = "content",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = PublishPage,
    responses(
        (status = 200, description = "The page as it is now", body = HomeRevision),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "home_draft_changed, home_live_changed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "home_picture_undescribed, invalid_home", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn publish_page(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<HomeRevision>, Error> {
    let id = path_id(id)?;
    let input: PublishPage = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let now = in_tx(&s, staff.tenant_id, async |tx| {
        pages::publish(tx, actor, id, input.revision, input.when).await
    })
    .await?;
    Ok(Json(now))
}

/// Takes the page out of the shop. Its sections, draft and date stay.
#[utoipa::path(
    post,
    path = "/admin/v1/pages/{id}/sections/take-down",
    tag = "content",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, description = "The page as it is now", body = HomeRevision),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn take_page_down(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<HomeRevision>, Error> {
    let id = path_id(id)?;
    let actor = &staff.user.user_id;
    let now = in_tx(&s, staff.tenant_id, async |tx| {
        pages::take_down(tx, actor, id).await
    })
    .await?;
    Ok(Json(now))
}

#[derive(Serialize, ToSchema)]
pub struct PageVersionList {
    pub items: Vec<PageVersion>,
}

/// The newest 50 published versions of the sections; the first is live. None before the first
/// change.
#[utoipa::path(
    get,
    path = "/admin/v1/pages/{id}/sections/versions",
    tag = "content",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = PageVersionList),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_page_versions(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<PageVersionList>, Error> {
    let id = path_id(id)?;
    let items = in_tx(&s, staff.tenant_id, async |tx| {
        pages::versions(tx, id).await
    })
    .await?;
    Ok(Json(PageVersionList { items }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
struct VersionPath {
    id: Uuid,
    version: Uuid,
}

/// Puts an earlier version of the sections live again, as a new version.
#[utoipa::path(
    post,
    path = "/admin/v1/pages/{id}/sections/versions/{version}/restore",
    tag = "content",
    security(("staff_jwt" = [])),
    params(TenantHeader, VersionPath),
    responses(
        (status = 204),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn restore_page_version(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<VersionPath>, PathRejection>,
) -> Result<StatusCode, Error> {
    let Path(VersionPath { id, version }) = path.map_err(|_| Error::NotFound)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        pages::restore(tx, actor, id, version).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
