//! Admin API (`/admin/v1`, spec §8.3). Staff JWT + `X-Tenant-Id` membership on every call;
//! every mutation writes the audit log in its transaction.

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use commerce::audit::export::ActivityExport;
use commerce::audit::{self, AuditFilter, AuditPage};
use commerce::idempotency::{self, Stored};
use commerce::markets::{self, Market, MarketUpdate, NewMarket};
use commerce::tenancy::{self, Membership, Role};
use platform::Error;
use platform::db::{TenantTx, staff_tx, tenant_tx};
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::auth::{Caller, StaffUser, TenantStaff};

const IDEMPOTENCY_KEY: HeaderName = HeaderName::from_static("idempotency-key");
pub const REPLAYED: HeaderName = HeaderName::from_static("idempotent-replayed");

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(me))
        .routes(routes!(list_markets, create_market))
        .routes(routes!(update_market))
        .routes(routes!(audit_log))
        .routes(routes!(export_audit_log))
}

#[derive(Serialize, ToSchema)]
pub struct Me {
    pub user_id: String,
    pub email: String,
    /// Tenants the user can act in (send one as `X-Tenant-Id`).
    pub memberships: Vec<Membership>,
    /// Platform superadmin (the job queue view, `/admin/v1/platform/*`).
    pub is_superadmin: bool,
    /// Whether this installation can read Google Search Console.
    pub search_console: bool,
    /// Whether this installation can connect a theme to GitHub.
    pub theme_github: bool,
}

/// The signed-in staff user and their tenants. Needs no `X-Tenant-Id`.
#[utoipa::path(
    get,
    path = "/admin/v1/me",
    tag = "admin",
    security(("staff_jwt" = [])),
    responses(
        (status = 200, body = Me),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn me(user: StaffUser, State(s): State<AppState>) -> Result<Json<Me>, Error> {
    let memberships = tenancy::memberships(&s.db, &user.user_id).await?;
    let is_superadmin = crate::admin_platform::is_superadmin(&s.db, &user.user_id).await?;
    Ok(Json(Me {
        user_id: user.user_id,
        email: user.email,
        memberships,
        is_superadmin,
        search_console: s.search_console.is_some(),
        theme_github: s.github.is_some(),
    }))
}

#[derive(Serialize, ToSchema)]
pub struct MarketList {
    pub items: Vec<Market>,
    /// Address of the default market's shop; absent without a verified domain.
    pub shop_url: Option<String>,
}

#[utoipa::path(
    get,
    path = "/admin/v1/markets",
    tag = "admin",
    security(("staff_jwt" = []), ("api_key" = ["products:read"]), ("api_key" = ["inventory:read"]), ("api_key" = ["orders:read"]), ("api_key" = ["customers:read"]), ("api_key" = ["discounts:read"]), ("api_key" = ["content:read"]), ("api_key" = ["themes:read"])),
    params(TenantHeader),
    responses(
        (status = 200, body = MarketList),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_markets(
    caller: Caller,
    State(s): State<AppState>,
) -> Result<Json<MarketList>, Error> {
    let mut tx = tenant_tx(&s.db, caller.tenant_id).await?;
    let items = markets::list(&mut tx).await?;
    let shop_url = markets::shop_host(&mut tx)
        .await?
        .map(|host| s.public_urls.base(&host));
    tx.commit().await?;
    Ok(Json(MarketList { items, shop_url }))
}

const CREATE_MARKET: &str = "POST /admin/v1/markets";

/// Creates a market (owner/admin; login at most 15 minutes old, else `401 reauth_required`).
/// Honors `Idempotency-Key`: a retry with the same key and body returns the original response
/// with `Idempotent-Replayed: true`; the same key with a different body is
/// `409 idempotency_conflict`.
#[utoipa::path(
    post,
    path = "/admin/v1/markets",
    tag = "admin",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdempotencyHeader),
    request_body = NewMarket,
    responses(
        (status = 201, body = Market),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_market(
    staff: TenantStaff,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    // Markets carry tax settings (`tax_mode`), a sensitive operation under A9.
    staff.require_fresh_auth()?;
    let input: NewMarket = parse_json(&body)?;
    let actor = staff.user.user_id.clone();
    create_idempotent(
        &s,
        staff.tenant_id,
        &headers,
        CREATE_MARKET,
        &input,
        async |tx| markets::create(tx, &actor, &input).await,
    )
    .await
}

/// Changes a market (owner/admin; login at most 15 minutes old, else `401 reauth_required`).
#[utoipa::path(
    patch,
    path = "/admin/v1/markets/{id}",
    tag = "admin",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = MarketUpdate,
    responses(
        (status = 200, body = Market),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn update_market(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Market>, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let id = path_id(id)?;
    let input: MarketUpdate = parse_json(&body)?;
    let actor = &staff.user.user_id;
    let market = in_tx(&s, staff.tenant_id, async |tx| {
        markets::update(tx, actor, id, input).await
    })
    .await?;
    Ok(Json(market))
}

/// The tenant's audit log, newest first (owner/admin).
#[utoipa::path(
    get,
    path = "/admin/v1/audit-log",
    tag = "admin",
    security(("staff_jwt" = [])),
    params(TenantHeader, AuditFilter, PeopleQuery, Paging),
    responses(
        (status = 200, body = AuditPage),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn audit_log(
    staff: TenantStaff,
    State(s): State<AppState>,
    filter: RawQuery,
    people: Result<Query<PeopleQuery>, QueryRejection>,
    paging: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<AuditPage>, Error> {
    staff.require(Role::Admin)?;
    let filter: AuditFilter = filter_params(filter)?;
    let with_people = query_params(people)?.with_people;
    let paging = query_params(paging)?;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            audit::list(tx, &filter, paging.cursor, paging.limit, with_people).await
        })
        .await?,
    ))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct PeopleQuery {
    /// Also return `people`.
    #[serde(default)]
    with_people: bool,
}

/// Every change the filter matches as a CSV file (UTF-8), in the words of the admin in
/// `locale`. `Content-Disposition` names the file.
/// Owner or admin, signed in within the last 15 minutes (A9); audited. More than 50 000 rows are refused with
/// `422 too_many_rows`.
#[utoipa::path(
    post,
    path = "/admin/v1/audit-log/export",
    tag = "admin",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = ActivityExport,
    responses(
        (status = 200, content_type = "text/csv", body = String),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn export_audit_log(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let request: ActivityExport = parse_json(&body)?;
    let file = audit::export::file_name(request.locale);
    let actor = &staff.user.user_id;
    let csv = audit::export::export(&s.db, staff.tenant_id, actor, &request).await?;
    csv_file(&file, csv)
}

/// `X-Tenant-Id` (documentation only; the extractors in [`crate::auth`] read it).
#[derive(IntoParams)]
#[into_params(parameter_in = Header)]
#[allow(dead_code)]
pub(crate) struct TenantHeader {
    /// The tenant to act in; the caller must be a member.
    #[param(rename = "X-Tenant-Id")]
    x_tenant_id: Uuid,
}

/// `Idempotency-Key` (documentation only).
#[derive(IntoParams)]
#[into_params(parameter_in = Header)]
#[allow(dead_code)]
pub(crate) struct IdempotencyHeader {
    /// 1-255 visible ASCII characters; kept for 24 hours.
    #[param(rename = "Idempotency-Key")]
    idempotency_key: Option<String>,
}

pub(crate) fn parse_json<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(body).map_err(|e| Error::Validation {
        code: "invalid_body",
        detail: e.to_string(),
    })
}

pub(crate) fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>, Error> {
    let Some(raw) = headers.get(IDEMPOTENCY_KEY) else {
        return Ok(None);
    };
    let key = raw
        .to_str()
        .map_err(|_| Error::BadRequest {
            code: "invalid_idempotency_key",
            detail: "Idempotency-Key must be visible ASCII".into(),
        })?
        .to_owned();
    idempotency::validate_key(&key)?;
    Ok(Some(key))
}

pub(crate) fn replay(stored: Stored) -> Response {
    let status = StatusCode::from_u16(stored.status).unwrap_or(StatusCode::OK);
    let mut res = (status, Json(stored.body)).into_response();
    res.headers_mut()
        .insert(REPLAYED, HeaderValue::from_static("true"));
    res
}

pub(crate) fn internal(e: serde_json::Error) -> Error {
    Error::Internal(e.to_string())
}

/// Runs `f` in a transaction of the caller's tenant and commits it.
pub(crate) async fn in_tx<T>(
    s: &AppState,
    tenant_id: Uuid,
    f: impl AsyncFnOnce(&mut TenantTx) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut tx = staff_tx(&s.db, tenant_id).await?;
    let out = f(&mut tx).await?;
    tx.commit().await?;
    Ok(out)
}

/// A create honoring `Idempotency-Key` (A12): the first request runs `create` and stores its
/// `201` response in the same transaction; a retry with the same key and body replays it
/// with `Idempotent-Replayed: true`; the same key with another body is `409`.
pub(crate) async fn create_idempotent<I, O>(
    s: &AppState,
    tenant_id: Uuid,
    headers: &HeaderMap,
    operation: &str,
    input: &I,
    create: impl AsyncFnOnce(&mut TenantTx) -> Result<O, Error>,
) -> Result<Response, Error>
where
    I: Serialize,
    O: Serialize,
{
    idempotent(
        s,
        tenant_id,
        headers,
        operation,
        input,
        StatusCode::CREATED,
        create,
    )
    .await
}

/// Like [`create_idempotent`], answering `status` (e.g. `202` for a queued action).
pub(crate) async fn idempotent<I, O>(
    s: &AppState,
    tenant_id: Uuid,
    headers: &HeaderMap,
    operation: &str,
    input: &I,
    status: StatusCode,
    create: impl AsyncFnOnce(&mut TenantTx) -> Result<O, Error>,
) -> Result<Response, Error>
where
    I: Serialize,
    O: Serialize,
{
    let key = idempotency_key(headers)?;
    let mut tx = tenant_tx(&s.db, tenant_id).await?;
    if let Some(key) = &key {
        let hash = idempotency::request_hash(&serde_json::to_vec(input).map_err(internal)?);
        if let Some(stored) = idempotency::begin(&mut tx, operation, key, &hash).await? {
            return Ok(replay(stored));
        }
    }
    let created = create(&mut tx).await?;
    let body = serde_json::to_value(&created).map_err(internal)?;
    if let Some(key) = &key {
        idempotency::finish(&mut tx, operation, key, status.as_u16(), &body).await?;
    }
    tx.commit().await?;
    Ok((status, Json(body)).into_response())
}

/// Query string, or `400 invalid_query` as problem+json.
pub(crate) fn query_params<T>(query: Result<Query<T>, QueryRejection>) -> Result<T, Error> {
    query.map(|Query(q)| q).map_err(|e| Error::BadRequest {
        code: "invalid_query",
        detail: e.body_text(),
    })
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Paging {
    /// `next_cursor` from the previous page.
    pub cursor: Option<Uuid>,
    /// Page size, 1-100 (default 50).
    pub limit: Option<i64>,
}

pub(crate) fn filter_params<T: serde::de::DeserializeOwned>(
    RawQuery(query): RawQuery,
) -> Result<T, Error> {
    serde_html_form::from_str(query.as_deref().unwrap_or_default()).map_err(|e| Error::Validation {
        code: "invalid_query",
        detail: e.to_string(),
    })
}

pub(crate) fn csv_file(name: &str, csv: Vec<u8>) -> Result<Response, Error> {
    let mut res = csv.into_response();
    let h = res.headers_mut();
    h.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/csv; charset=utf-8"),
    );
    h.insert(
        header::CONTENT_DISPOSITION,
        HeaderValue::from_str(&format!("attachment; filename=\"{name}\""))
            .map_err(|e| Error::Internal(format!("file name: {e}")))?,
    );
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

/// A resource id from the path; a malformed one is simply not found.
pub(crate) fn path_id(path: Result<Path<Uuid>, PathRejection>) -> Result<Uuid, Error> {
    path.map(|Path(id)| id).map_err(|_| Error::NotFound)
}

/// `{id}` path parameter (documentation only).
#[derive(IntoParams)]
#[into_params(parameter_in = Path)]
#[allow(dead_code)]
pub(crate) struct IdParam {
    id: Uuid,
}
