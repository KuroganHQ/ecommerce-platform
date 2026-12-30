use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use commerce::home::{self, HomeEditor, HomeHero, HomeRevision, HomeSection, HomeVersion, Shown};
use commerce::themes::{self, PreviewLink, ShopPage};
use platform::Error;
use platform::db::tenant_snapshot;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{IdParam, TenantHeader, in_tx, parse_json, path_id, query_params};
use crate::admin_themes::keys;
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(get_home))
        .routes(routes!(save_home_draft, discard_home_draft))
        .routes(routes!(preview_home))
        .routes(routes!(publish_home))
        .routes(routes!(list_home_versions))
        .routes(routes!(restore_home_version))
}

/// The live home page and its draft, what the draft lacks, and the A/B test that locks the hero.
#[utoipa::path(
    get,
    path = "/admin/v1/home",
    tag = "home",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = HomeEditor))
)]
async fn get_home(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<HomeEditor>, Error> {
    let mut tx = tenant_snapshot(&s.db, staff.tenant_id).await?;
    let editor = home::editor(&mut tx, &s.public_urls, Utc::now()).await?;
    Ok(Json(editor))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HomeDraft {
    pub hero: HomeHero,
    /// The sections under the hero, in their order: at most 11. Left out = the live ones.
    pub sections: Option<Vec<HomeSection>>,
    /// The `winner_since` the editor has read; a draft older than the live winner is refused.
    pub winner_since: Option<DateTime<Utc>>,
    /// The `revision` the editor has read or saved last; if there is another draft by now, or a
    /// newer live version where there was no draft, nothing is saved. The draft keeps what it says
    /// about the live page. Left out = no check.
    pub revision: Option<HomeRevision>,
}

#[derive(Serialize, ToSchema)]
pub struct SavedDraft {
    /// New at every save.
    pub id: Uuid,
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PublishDraft {
    /// The `id` of the saved draft.
    pub draft: Uuid,
    /// The `revision` of the editor; if the live page is not the one the draft was made from,
    /// nothing is published. Left out = no check.
    pub revision: Option<HomeRevision>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct NamedDraft {
    /// The `id` of the saved draft; another one stays. Left out = whatever is saved.
    pub draft: Option<Uuid>,
}

/// Saves the draft of the home page, which only a preview shows.
#[utoipa::path(
    put,
    path = "/admin/v1/home/draft",
    tag = "home",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = HomeDraft,
    responses(
        (status = 200, body = SavedDraft),
        (status = 409, description = "hero_test_running, hero_winner_newer, home_draft_changed", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_body, invalid_home, invalid_home_image, unknown_reference", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn save_home_draft(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<SavedDraft>, Error> {
    let draft: HomeDraft = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let id = in_tx(&s, staff.tenant_id, async |tx| {
        home::save_draft(
            tx,
            actor,
            draft.hero,
            draft.sections,
            draft.winner_since,
            draft.revision,
        )
        .await
    })
    .await?;
    Ok(Json(SavedDraft { id }))
}

/// Drops the draft; the live home page stays.
#[utoipa::path(
    delete,
    path = "/admin/v1/home/draft",
    tag = "home",
    security(("staff_jwt" = [])),
    params(TenantHeader, NamedDraft),
    responses(
        (status = 204),
        (status = 409, description = "home_draft_changed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn discard_home_draft(
    staff: TenantStaff,
    State(s): State<AppState>,
    query: Result<Query<NamedDraft>, QueryRejection>,
) -> Result<StatusCode, Error> {
    let NamedDraft { draft } = query_params(query)?;
    in_tx(&s, staff.tenant_id, async |tx| {
        home::discard(tx, draft).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct HomePreview {
    /// A language of one of the shop's markets.
    #[schema(example = "sk")]
    pub locale: String,
    /// A market with this language and a domain; left out = the one that speaks it first.
    pub market: Option<Uuid>,
    /// Show the live page also when there is a draft.
    #[serde(default)]
    pub live: bool,
}

/// A preview link (1 hour) that shows the draft, or the live page, in the live theme, in one
/// market and language.
#[utoipa::path(
    post,
    path = "/admin/v1/home/preview",
    tag = "home",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = HomePreview,
    responses(
        (status = 200, body = PreviewLink),
        (status = 409, description = "no_live_theme | no_domain", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn preview_home(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<PreviewLink>, Error> {
    let input: HomePreview = parse_json(&body)?;
    let keys = keys(&s)?;
    let link = in_tx(&s, staff.tenant_id, async |tx| {
        let shown = if input.live {
            Shown::Live
        } else {
            Shown::DraftOrLive
        };
        let page = ShopPage {
            path: "/",
            locale: &input.locale,
            market: input.market,
        };
        themes::page_link(tx, keys, &s.public_urls, shown, page, Utc::now()).await
    })
    .await?;
    Ok(Json(link))
}

/// Makes the named draft the live home page, if it is still the shop's draft.
#[utoipa::path(
    post,
    path = "/admin/v1/home/publish",
    tag = "home",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = PublishDraft,
    responses(
        (status = 204),
        (status = 409, description = "home_draft_changed, home_live_changed, hero_test_running, home_test_running", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "home_picture_undescribed, invalid_home", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn publish_home(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<StatusCode, Error> {
    let input: PublishDraft = parse_json(&body)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        home::publish(tx, actor, input.draft, input.revision).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Serialize, ToSchema)]
pub struct HomeVersionList {
    pub items: Vec<HomeVersion>,
}

/// The newest 50 published versions of the home page; the first is live.
#[utoipa::path(
    get,
    path = "/admin/v1/home/versions",
    tag = "home",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = HomeVersionList))
)]
async fn list_home_versions(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<HomeVersionList>, Error> {
    let items = in_tx(&s, staff.tenant_id, home::versions).await?;
    Ok(Json(HomeVersionList { items }))
}

/// Puts an earlier version live again, as a new version.
#[utoipa::path(
    post,
    path = "/admin/v1/home/versions/{id}/restore",
    tag = "home",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "hero_test_running, home_test_running", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn restore_home_version(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = &staff.user.user_id;
    in_tx(&s, staff.tenant_id, async |tx| {
        home::restore(tx, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}
