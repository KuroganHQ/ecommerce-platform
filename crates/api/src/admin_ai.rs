//! AI helpers Admin API (spec §12): usage + quota, glossary, proposals (descriptions, SEO,
//! translations) accepted per field, AI markers, and bulk edit by prompt. Every staff member
//! may use them; writes go through the catalog/content/pricing services and the audit log.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use commerce::ai::alt_text::{self, Backfill};
use commerce::ai::chat::{self, Conversation, ConversationSummary, NewMessage};
use commerce::ai::fields::EntityType;
use commerce::ai::glossary::{self, Glossary};
use commerce::ai::marks::{self, AiMarkList};
use commerce::ai::plan::{self, BulkPlan, NewPlan};
use commerce::ai::proposals::{self, AcceptProposal, NewProposal, Proposal};
use commerce::ai::settings::{self, AiSettings, AiSettingsChange};
use commerce::ai::shop_start::{self, NewShopStart, Part, ShopStart};
use commerce::ai::{self, UsageSummary};
use commerce::tenancy::Role;
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use crate::AppState;
use crate::admin::{
    IdParam, IdempotencyHeader, TenantHeader, idempotent, in_tx, parse_json, path_id, query_params,
};
use crate::auth::TenantStaff;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(usage))
        .routes(routes!(get_ai_settings, put_ai_settings))
        .routes(routes!(backfill_alt_texts))
        .routes(routes!(get_glossary, put_glossary))
        .routes(routes!(create_proposal))
        .routes(routes!(get_proposal))
        .routes(routes!(accept_proposal))
        .routes(routes!(discard_proposal))
        .routes(routes!(list_marks))
        .routes(routes!(create_plan))
        .routes(routes!(get_plan))
        .routes(routes!(apply_plan))
        .routes(routes!(discard_plan))
        .routes(routes!(list_conversations, start_conversation))
        .routes(routes!(get_conversation))
        .routes(routes!(send_message))
        .routes(routes!(get_shop_start, create_shop_start))
        .routes(routes!(approve_shop_start))
}

/// This month's AI usage of the shop, its token allowance and the provider in use.
#[utoipa::path(
    get,
    path = "/admin/v1/ai/usage",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = UsageSummary))
)]
async fn usage(staff: TenantStaff, State(s): State<AppState>) -> Result<Json<UsageSummary>, Error> {
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| ai::usage(tx, &s.ai).await).await?,
    ))
}

/// The shop's AI switches. Each is off until an admin turns it on.
#[utoipa::path(
    get,
    path = "/admin/v1/ai/settings",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = AiSettings))
)]
async fn get_ai_settings(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<AiSettings>, Error> {
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| settings::get(tx).await).await?,
    ))
}

/// Changes the AI switches; a switch left out keeps its value. Owner or admin; audited. Turning
/// review summaries on queues one summary per product with at least 5 published verified
/// reviews, and changing them purges the shop's cached pages. Alt texts apply to images uploaded
/// after they were turned on. Insight hypotheses start with the next nightly run.
#[utoipa::path(
    put,
    path = "/admin/v1/ai/settings",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = AiSettingsChange,
    responses(
        (status = 200, body = AiSettings),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_ai_settings(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<AiSettings>, Error> {
    staff.require(Role::Admin)?;
    let change: AiSettingsChange = parse_json(&body)?;
    let actor = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            settings::put(tx, actor, &change).await
        })
        .await?,
    ))
}

/// Queues AI alt texts for product images uploaded before the switch went on: one job per
/// product with a ready image missing an alt text in some market language. Owner or admin.
#[utoipa::path(
    post,
    path = "/admin/v1/ai/alt-texts/backfill",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 202, body = Backfill),
        (status = 402, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn backfill_alt_texts(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    let queued = in_tx(&s, staff.tenant_id, async |tx| {
        alt_text::backfill(tx, &s.ai).await
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(queued)).into_response())
}

/// Terms translations must keep (brand names) or translate one fixed way.
#[utoipa::path(
    get,
    path = "/admin/v1/ai/glossary",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = Glossary))
)]
async fn get_glossary(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<Glossary>, Error> {
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| glossary::get(tx).await).await?,
    ))
}

/// Replaces the glossary (at most 500 terms). Audited.
#[utoipa::path(
    put,
    path = "/admin/v1/ai/glossary",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = Glossary,
    responses(
        (status = 200, body = Glossary),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn put_glossary(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<Glossary>, Error> {
    let input: Glossary = parse_json(&body)?;
    let actor = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            glossary::put(tx, actor, &input).await
        })
        .await?,
    ))
}

/// Starts generating a proposal (a job): poll `GET /ai/proposals/{id}` until it is `ready`
/// or `failed`. `402 ai_quota_exceeded` when the monthly allowance is used up.
#[utoipa::path(
    post,
    path = "/admin/v1/ai/proposals",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = NewProposal,
    responses(
        (status = 202, body = Proposal),
        (status = 402, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_proposal(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    let input: NewProposal = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let p = in_tx(&s, staff.tenant_id, async |tx| {
        proposals::create(tx, &s.ai, actor, &input).await
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(p)).into_response())
}

#[utoipa::path(
    get,
    path = "/admin/v1/ai/proposals/{id}",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Proposal),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_proposal(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<uuid::Uuid>, PathRejection>,
) -> Result<Json<Proposal>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| proposals::get(tx, id).await).await?,
    ))
}

/// Writes the chosen fields through the entity's service (audited) and labels them as
/// AI-generated. `409 proposal_stale` when a field changed since the proposal was made.
#[utoipa::path(
    post,
    path = "/admin/v1/ai/proposals/{id}/accept",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = AcceptProposal,
    responses(
        (status = 200, body = Proposal),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn accept_proposal(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<uuid::Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Proposal>, Error> {
    let id = path_id(id)?;
    let input: AcceptProposal = parse_json(&body)?;
    let actor = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            proposals::accept(tx, actor, id, &input).await
        })
        .await?,
    ))
}

#[utoipa::path(
    post,
    path = "/admin/v1/ai/proposals/{id}/discard",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Proposal),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn discard_proposal(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<uuid::Uuid>, PathRejection>,
) -> Result<Json<Proposal>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            proposals::discard(tx, id).await
        })
        .await?,
    ))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct MarksQuery {
    pub entity_type: EntityType,
    /// The entity's id (a menu's handle).
    pub entity_id: String,
}

/// Fields of an entity whose current text was written by AI (AI Act transparency labels).
#[utoipa::path(
    get,
    path = "/admin/v1/ai/marks",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, MarksQuery),
    responses(
        (status = 200, body = AiMarkList),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_marks(
    staff: TenantStaff,
    State(s): State<AppState>,
    query: Result<Query<MarksQuery>, QueryRejection>,
) -> Result<Json<AiMarkList>, Error> {
    let q = query_params(query)?;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            marks::list(tx, q.entity_type, &q.entity_id).await
        })
        .await?,
    ))
}

/// Starts planning a bulk edit from the staff's request (a job): poll
/// `GET /ai/bulk-plans/{id}`; a `ready` plan carries the target count and a preview (the dry
/// run). Nothing changes until the plan is applied.
#[utoipa::path(
    post,
    path = "/admin/v1/ai/bulk-plans",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = NewPlan,
    responses(
        (status = 202, body = BulkPlan),
        (status = 402, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_plan(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    let input: NewPlan = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let p = in_tx(&s, staff.tenant_id, async |tx| {
        plan::create(tx, &s.ai, actor, &input).await
    })
    .await?;
    Ok((StatusCode::ACCEPTED, Json(p)).into_response())
}

#[utoipa::path(
    get,
    path = "/admin/v1/ai/bulk-plans/{id}",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = BulkPlan),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_plan(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<uuid::Uuid>, PathRejection>,
) -> Result<Json<BulkPlan>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| plan::get(tx, id).await).await?,
    ))
}

/// Closes a `ready` plan without applying it.
#[utoipa::path(
    post,
    path = "/admin/v1/ai/bulk-plans/{id}/discard",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = BulkPlan),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn discard_plan(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<uuid::Uuid>, PathRejection>,
) -> Result<Json<BulkPlan>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| plan::discard(tx, id).await).await?,
    ))
}

const APPLY_PLAN: &str = "POST /admin/v1/ai/bulk-plans/{id}/apply";

/// Confirms a `ready` plan and applies it in the background (progress on the plan). Plans that
/// change prices need a sign-in at most 15 minutes old (`401 reauth_required`, A9). Honors
/// `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/ai/bulk-plans/{id}/apply",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam, IdempotencyHeader),
    responses(
        (status = 202, body = BulkPlan),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn apply_plan(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<uuid::Uuid>, PathRejection>,
    headers: HeaderMap,
) -> Result<Response, Error> {
    let id = path_id(id)?;
    let fresh = staff.require_fresh_auth().is_ok();
    let actor = staff.user.user_id.clone();
    idempotent(
        &s,
        staff.tenant_id,
        &headers,
        APPLY_PLAN,
        &id,
        StatusCode::ACCEPTED,
        async |tx| plan::confirm(tx, &actor, id, fresh).await,
    )
    .await
}

#[derive(Serialize, ToSchema)]
#[schema(as = AiChatConversationList)]
pub struct ConversationList {
    pub items: Vec<ConversationSummary>,
}

/// The caller's own conversations with the assistant, last used first (at most 50).
#[utoipa::path(
    get,
    path = "/admin/v1/ai/conversations",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses((status = 200, body = ConversationList))
)]
async fn list_conversations(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<ConversationList>, Error> {
    let subject = &staff.user.user_id;
    let items = in_tx(&s, staff.tenant_id, async |tx| {
        chat::list(tx, subject).await
    })
    .await?;
    Ok(Json(ConversationList { items }))
}

/// One of the caller's own conversations; anyone else's is a 404. Poll it while the last reply
/// is `pending`.
#[utoipa::path(
    get,
    path = "/admin/v1/ai/conversations/{id}",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Conversation),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_conversation(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<uuid::Uuid>, PathRejection>,
) -> Result<Json<Conversation>, Error> {
    let id = path_id(id)?;
    let subject = &staff.user.user_id;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            chat::get(tx, subject, id).await
        })
        .await?,
    ))
}

const START_CONVERSATION: &str = "POST /admin/v1/ai/conversations";
const SEND_MESSAGE: &str = "POST /admin/v1/ai/conversations/{id}/messages";

/// Starts a conversation with its first message; a job writes the reply. A used-up allowance, a
/// refusal or an outage ends as a `failed` reply with a code. Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/ai/conversations",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdempotencyHeader),
    request_body = NewMessage,
    responses(
        (status = 202, body = Conversation),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn start_conversation(
    staff: TenantStaff,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: NewMessage = parse_json(&body)?;
    let subject = staff.user.user_id.clone();
    idempotent(
        &s,
        staff.tenant_id,
        &headers,
        START_CONVERSATION,
        &(&subject, &input),
        StatusCode::ACCEPTED,
        async |tx| chat::start(tx, &subject, &input).await,
    )
    .await
}

/// Sends the next message of one of the caller's own conversations, like starting one.
/// `409 reply_pending` while the previous reply is being written. Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/ai/conversations/{id}/messages",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam, IdempotencyHeader),
    request_body = NewMessage,
    responses(
        (status = 202, body = Conversation),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn send_message(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<uuid::Uuid>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let id = path_id(id)?;
    let input: NewMessage = parse_json(&body)?;
    let subject = staff.user.user_id.clone();
    idempotent(
        &s,
        staff.tenant_id,
        &headers,
        SEND_MESSAGE,
        &(&subject, id, &input),
        StatusCode::ACCEPTED,
        async |tx| chat::send(tx, &subject, id, &input).await,
    )
    .await
}

const CREATE_SHOP_START: &str = "POST /admin/v1/ai/shop-start";

#[derive(Serialize, ToSchema)]
pub struct CurrentShopStart {
    /// Null before the first one.
    pub proposal: Option<ShopStart>,
}

/// The proposed first version of the shop. Owner or admin, like the other calls for it.
#[utoipa::path(
    get,
    path = "/admin/v1/ai/shop-start",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    responses(
        (status = 200, body = CurrentShopStart),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_shop_start(
    staff: TenantStaff,
    State(s): State<AppState>,
) -> Result<Json<CurrentShopStart>, Error> {
    staff.require(Role::Admin)?;
    let proposal = in_tx(&s, staff.tenant_id, shop_start::current).await?;
    Ok(Json(CurrentShopStart { proposal }))
}

/// Has a theme with colours and fonts, a home page and drafts of the named products proposed (a
/// job): poll `GET /ai/shop-start` until it is `ready` or `failed`. A repeated request returns the
/// proposal that is there and costs nothing; another description replaces it. Honors
/// `Idempotency-Key`: without it, the same request after a failed proposal is a new one.
#[utoipa::path(
    post,
    path = "/admin/v1/ai/shop-start",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdempotencyHeader),
    request_body = NewShopStart,
    responses(
        (status = 202, body = ShopStart),
        (status = 402, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "idempotency_conflict", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_body, invalid_shop_start", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_shop_start(
    staff: TenantStaff,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    let input: NewShopStart = parse_json(&body)?;
    idempotent(
        &s,
        staff.tenant_id,
        &headers,
        CREATE_SHOP_START,
        &input,
        StatusCode::ACCEPTED,
        async |tx| shop_start::create(tx, &s.ai, &staff.user.user_id, &input).await,
    )
    .await
}

/// Takes one part of the proposal into the shop; the others can wait. Repeating it changes
/// nothing. `409 shop_has_content` asks for `replace` where the shop has something of its own;
/// `422 texts_not_checked` asks the owner to confirm having checked the texts of the part.
#[utoipa::path(
    post,
    path = "/admin/v1/ai/shop-start/{id}/approve",
    tag = "ai",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = Part,
    responses(
        (status = 200, body = ShopStart),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "proposal_not_ready, shop_has_content, builds_in_progress, no_presets, theme_test_running, hero_test_running, home_test_running", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn approve_shop_start(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<uuid::Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<ShopStart>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let part: Part = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let start = in_tx(&s, staff.tenant_id, async |tx| {
        shop_start::approve(tx, &s.storage, actor, id, part).await
    })
    .await?;
    if matches!(part, Part::Theme { .. }) {
        s.edge.tenant(staff.tenant_id).await;
    }
    Ok(Json(start))
}
