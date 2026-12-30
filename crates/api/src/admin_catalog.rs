//! Catalog Admin API (spec §8.3): products, categories, parameters, tax categories.
//! Any member may edit the catalog (role `staff` and up). Creates honor `Idempotency-Key`;
//! every mutation is audited and publishes an outbox event (in `commerce::catalog`).

use std::collections::HashSet;

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use chrono::{NaiveDate, Utc};
use commerce::catalog::categories::{
    self, Category, CategoryMove, CategoryNode, CategorySizeGuide, CategoryUpdate, NewCategory,
};
use commerce::catalog::parameters::{self, Parameter, ParameterInput, ParameterPage};
use commerce::catalog::products::export::ProductExport;
use commerce::catalog::products::{
    self, Product, ProductFilter, ProductInput, ProductPage, ProductStatus,
};
use commerce::catalog::tax::{self, TaxCategory};
use commerce::invoicing::prague;
use commerce::tenancy::Role;
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{
    IdParam, IdempotencyHeader, Paging, TenantHeader, create_idempotent, csv_file, filter_params,
    in_tx, parse_json, path_id, query_params,
};
use crate::auth::{Caller, TenantStaff};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_products, create_product))
        .routes(routes!(list_brands))
        .routes(routes!(export_listed_products))
        .routes(routes!(set_product_status))
        .routes(routes!(set_product_size_guide))
        .routes(routes!(get_product, replace_product, delete_product))
        .routes(routes!(category_tree, create_category))
        .routes(routes!(category_size_guide))
        .routes(routes!(get_category, update_category, delete_category))
        .routes(routes!(move_category))
        .routes(routes!(list_parameters, create_parameter))
        .routes(routes!(get_parameter, update_parameter, delete_parameter))
        .routes(routes!(list_tax_categories))
}

// ---------------------------------------------------------------------------------------
// Products

/// Products, newest first, with filters and cursor pagination.
#[utoipa::path(
    get,
    path = "/admin/v1/products",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:read"])),
    params(TenantHeader, ProductFilter, Paging),
    responses(
        (status = 200, body = ProductPage),
        (status = 400, body = platform::Problem, content_type = "application/problem+json"),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_products(
    caller: Caller,
    State(s): State<AppState>,
    filter: RawQuery,
    paging: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<ProductPage>, Error> {
    let filter: ProductFilter = filter_params(filter)?;
    let paging = query_params(paging)?;
    let page = in_tx(&s, caller.tenant_id, async |tx| {
        products::list(tx, &filter, paging.cursor, paging.limit.unwrap_or(50)).await
    })
    .await?;
    Ok(Json(page))
}

#[derive(Serialize, ToSchema)]
pub struct BrandList {
    pub items: Vec<String>,
}

/// Every brand of the shop's products: the values of the `brand` filter of the product list.
#[utoipa::path(
    get,
    path = "/admin/v1/products/brands",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:read"])),
    params(TenantHeader),
    responses((status = 200, body = BrandList))
)]
async fn list_brands(caller: Caller, State(s): State<AppState>) -> Result<Json<BrandList>, Error> {
    let items = in_tx(&s, caller.tenant_id, products::brands).await?;
    Ok(Json(BrandList { items }))
}

/// Every product the filter matches, or the given ones, as a CSV file (UTF-8) to read, one row per
/// product, in the words of the admin in `locale`. `Content-Disposition` names the file. A product
/// import does not take it back: that file is `GET /admin/v1/products/export`. Owner or admin;
/// audited. More than 50 000 rows are refused with `422 too_many_rows`.
#[utoipa::path(
    post,
    path = "/admin/v1/products/export",
    tag = "catalog",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = ProductExport,
    responses(
        (status = 200, content_type = "text/csv", body = String),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn export_listed_products(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    let request: ProductExport = parse_json(&body)?;
    let file = products::export::file_name(request.locale);
    let actor = &staff.user.user_id;
    let csv = products::export::export(&s.db, staff.tenant_id, actor, &request).await?;
    csv_file(&file, csv)
}

/// Creates a product document (attributes, translations, options, variants, categories,
/// media, parameter values, tax categories). Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/products",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader, IdempotencyHeader),
    request_body = ProductInput,
    responses(
        (status = 201, body = Product),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json",
         description = "`sku_taken`, `slug_taken`, `idempotency_conflict`"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_product(
    caller: Caller,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: ProductInput = parse_json(&body)?;
    let actor = caller.actor().to_owned();
    create_idempotent(
        &s,
        caller.tenant_id,
        &headers,
        "POST /admin/v1/products",
        &input,
        async |tx| products::create(tx, &actor, &input).await,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/admin/v1/products/{id}",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Product),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_product(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Product>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| products::get(tx, id).await).await?,
    ))
}

/// Replaces the whole product document. Variants listed with an `id` are updated in place
/// (their ids stay stable), variants without one are created, unlisted ones are deleted.
#[utoipa::path(
    put,
    path = "/admin/v1/products/{id}",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader, IdParam),
    request_body = ProductInput,
    responses(
        (status = 200, body = Product),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn replace_product(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Product>, Error> {
    let id = path_id(id)?;
    let input: ProductInput = parse_json(&body)?;
    let actor = caller.actor();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            products::replace(tx, actor, id, &input).await
        })
        .await?,
    ))
}

#[utoipa::path(
    delete,
    path = "/admin/v1/products/{id}",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn delete_product(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        products::delete(tx, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub const MAX_STATUS_PRODUCTS: usize = 100;

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProductStatusChange {
    /// 1-100 different products.
    pub ids: Vec<Uuid>,
    pub status: ProductStatus,
}

#[derive(Serialize, ToSchema)]
pub struct ProductStatusResult {
    /// One entry per product, in the order of the request.
    pub items: Vec<ProductStatusItem>,
}

#[derive(Serialize, ToSchema)]
pub struct ProductStatusItem {
    pub id: Uuid,
    /// Why this product stayed as it was; absent when it has the asked value now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<platform::Problem>,
}

/// Sets the status of up to 100 products, each like a save of its whole document: the same
/// checks, history and event. A refused product does not stop the others.
#[utoipa::path(
    post,
    path = "/admin/v1/products/status",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader),
    request_body = ProductStatusChange,
    responses(
        (status = 200, body = ProductStatusResult),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json",
         description = "`invalid_products`"),
    )
)]
async fn set_product_status(
    caller: Caller,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<ProductStatusResult>, Error> {
    let input: ProductStatusChange = parse_json(&body)?;
    change_products(&s, &caller, input.ids, Change::Status(input.status)).await
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ProductSizeGuideChange {
    /// 1-100 different products.
    pub ids: Vec<Uuid>,
    /// The page with the guide; `null` leaves the products to their categories.
    pub size_guide_id: Option<Uuid>,
}

/// Gives up to 100 products one size guide of their own, each like a save of its whole document.
/// A refused product does not stop the others.
#[utoipa::path(
    post,
    path = "/admin/v1/products/size-guide",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader),
    request_body = ProductSizeGuideChange,
    responses(
        (status = 200, body = ProductStatusResult),
        (status = 401, body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json",
         description = "`invalid_products`"),
    )
)]
async fn set_product_size_guide(
    caller: Caller,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Json<ProductStatusResult>, Error> {
    let input: ProductSizeGuideChange = parse_json(&body)?;
    let change = Change::SizeGuide(input.size_guide_id);
    change_products(&s, &caller, input.ids, change).await
}

#[derive(Clone, Copy)]
enum Change {
    Status(ProductStatus),
    SizeGuide(Option<Uuid>),
}

async fn change_products(
    s: &AppState,
    caller: &Caller,
    ids: Vec<Uuid>,
    change: Change,
) -> Result<Json<ProductStatusResult>, Error> {
    let distinct: HashSet<Uuid> = ids.iter().copied().collect();
    if !(1..=MAX_STATUS_PRODUCTS).contains(&ids.len()) || distinct.len() != ids.len() {
        return Err(Error::Validation {
            code: "invalid_products",
            detail: format!("ids must be 1-{MAX_STATUS_PRODUCTS} different products"),
        });
    }
    let actor = caller.actor();
    let mut items = Vec::with_capacity(ids.len());
    for id in ids {
        let saved = in_tx(s, caller.tenant_id, async |tx| match change {
            Change::Status(status) => products::set_status(tx, actor, id, status).await,
            Change::SizeGuide(page) => products::set_size_guide(tx, actor, id, page).await,
        })
        .await;
        let error = match saved {
            Ok(()) => None,
            Err(e) if e.status().is_client_error() => Some(e.problem()),
            Err(e) => return Err(e),
        };
        items.push(ProductStatusItem { id, error });
    }
    Ok(Json(ProductStatusResult { items }))
}

// ---------------------------------------------------------------------------------------
// Categories

#[derive(Serialize, ToSchema)]
pub struct CategoryTree {
    /// Root categories with nested `children`, siblings in position order.
    pub items: Vec<CategoryNode>,
}

#[utoipa::path(
    get,
    path = "/admin/v1/categories",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:read"])),
    params(TenantHeader),
    responses((status = 200, body = CategoryTree))
)]
async fn category_tree(
    caller: Caller,
    State(s): State<AppState>,
) -> Result<Json<CategoryTree>, Error> {
    let items = in_tx(&s, caller.tenant_id, async |tx| categories::tree(tx).await).await?;
    Ok(Json(CategoryTree { items }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct CategoryIds {
    /// In the query, repeat the key for each category.
    #[serde(default)]
    #[param(max_items = 50)]
    pub category_id: Vec<Uuid>,
}

#[derive(Serialize, ToSchema)]
pub struct AppliedSizeGuide {
    /// Absent when neither the categories nor their parents have one.
    pub size_guide: Option<CategorySizeGuide>,
}

/// The size guide that a product in these categories takes over when it has none of its own.
#[utoipa::path(
    get,
    path = "/admin/v1/categories/size-guide",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:read"])),
    params(TenantHeader, CategoryIds),
    responses((status = 200, body = AppliedSizeGuide))
)]
async fn category_size_guide(
    caller: Caller,
    State(s): State<AppState>,
    query: RawQuery,
) -> Result<Json<AppliedSizeGuide>, Error> {
    let ids: CategoryIds = filter_params(query)?;
    let size_guide = in_tx(&s, caller.tenant_id, async |tx| {
        categories::size_guide(tx, &ids.category_id).await
    })
    .await?;
    Ok(Json(AppliedSizeGuide { size_guide }))
}

/// Creates a category at the end of its siblings. Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/categories",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader, IdempotencyHeader),
    request_body = NewCategory,
    responses(
        (status = 201, body = Category),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_category(
    caller: Caller,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: NewCategory = parse_json(&body)?;
    let actor = caller.actor().to_owned();
    create_idempotent(
        &s,
        caller.tenant_id,
        &headers,
        "POST /admin/v1/categories",
        &input,
        async |tx| categories::create(tx, &actor, &input).await,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/admin/v1/categories/{id}",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Category),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_category(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Category>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            categories::get(tx, id).await
        })
        .await?,
    ))
}

/// Updates translations and image; use `/move` to change the parent or position.
#[utoipa::path(
    put,
    path = "/admin/v1/categories/{id}",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader, IdParam),
    request_body = CategoryUpdate,
    responses(
        (status = 200, body = Category),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn update_category(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Category>, Error> {
    let id = path_id(id)?;
    let input: CategoryUpdate = parse_json(&body)?;
    let actor = caller.actor();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            categories::update(tx, actor, id, &input).await
        })
        .await?,
    ))
}

/// Moves a category with its subtree. Into its own subtree: `422 category_cycle`.
#[utoipa::path(
    post,
    path = "/admin/v1/categories/{id}/move",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader, IdParam),
    request_body = CategoryMove,
    responses(
        (status = 200, body = Category),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn move_category(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Category>, Error> {
    let id = path_id(id)?;
    let input: CategoryMove = parse_json(&body)?;
    let actor = caller.actor();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            categories::move_to(tx, actor, id, &input).await
        })
        .await?,
    ))
}

/// Deletes a category without subcategories (`409 has_children` otherwise).
#[utoipa::path(
    delete,
    path = "/admin/v1/categories/{id}",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn delete_category(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        categories::delete(tx, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------------------
// Parameters

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ParameterQuery {
    /// `next_cursor` from the previous page.
    pub cursor: Option<String>,
    /// Page size, 1-100 (default 100).
    pub limit: Option<i64>,
}

/// Parameters ordered by key.
#[utoipa::path(
    get,
    path = "/admin/v1/parameters",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:read"])),
    params(TenantHeader, ParameterQuery),
    responses(
        (status = 200, body = ParameterPage),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_parameters(
    caller: Caller,
    State(s): State<AppState>,
    query: Result<Query<ParameterQuery>, QueryRejection>,
) -> Result<Json<ParameterPage>, Error> {
    let q = query_params(query)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            parameters::list(tx, q.cursor.as_deref(), q.limit.unwrap_or(100)).await
        })
        .await?,
    ))
}

/// Honors `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/parameters",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader, IdempotencyHeader),
    request_body = ParameterInput,
    responses(
        (status = 201, body = Parameter),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_parameter(
    caller: Caller,
    State(s): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let input: ParameterInput = parse_json(&body)?;
    let actor = caller.actor().to_owned();
    create_idempotent(
        &s,
        caller.tenant_id,
        &headers,
        "POST /admin/v1/parameters",
        &input,
        async |tx| parameters::create(tx, &actor, &input).await,
    )
    .await
}

#[utoipa::path(
    get,
    path = "/admin/v1/parameters/{id}",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Parameter),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_parameter(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Parameter>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            parameters::get(tx, id).await
        })
        .await?,
    ))
}

/// The kind cannot change while products have values (`409 parameter_in_use`).
#[utoipa::path(
    put,
    path = "/admin/v1/parameters/{id}",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader, IdParam),
    request_body = ParameterInput,
    responses(
        (status = 200, body = Parameter),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn update_parameter(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<Parameter>, Error> {
    let id = path_id(id)?;
    let input: ParameterInput = parse_json(&body)?;
    let actor = caller.actor();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            parameters::update(tx, actor, id, &input).await
        })
        .await?,
    ))
}

/// Deletes the parameter and its values on all products.
#[utoipa::path(
    delete,
    path = "/admin/v1/parameters/{id}",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204, description = "Deleted"),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn delete_parameter(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        parameters::delete(tx, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------------------
// Tax categories (read-only statutory data, A3)

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TaxQuery {
    /// ISO 3166-1 alpha-2, e.g. `CZ`; all EU countries when omitted.
    pub country: Option<String>,
    /// Rates in force on this date (default today).
    pub at: Option<NaiveDate>,
}

#[derive(Serialize, ToSchema)]
pub struct TaxCategoryList {
    pub items: Vec<TaxCategory>,
}

/// Tax categories and rates in force on a date. Products map to one per country
/// (`tax_categories` in the product document) and default to `standard`.
#[utoipa::path(
    get,
    path = "/admin/v1/tax-categories",
    tag = "catalog",
    security(("staff_jwt" = []), ("api_key" = ["products:read"])),
    params(TenantHeader, TaxQuery),
    responses(
        (status = 200, body = TaxCategoryList),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_tax_categories(
    caller: Caller,
    State(s): State<AppState>,
    query: Result<Query<TaxQuery>, QueryRejection>,
) -> Result<Json<TaxCategoryList>, Error> {
    let q = query_params(query)?;
    let at = q.at.unwrap_or_else(|| prague::date(Utc::now()));
    let items = in_tx(&s, caller.tenant_id, async |tx| {
        tax::list(tx, q.country.as_deref(), at).await
    })
    .await?;
    Ok(Json(TaxCategoryList { items }))
}
