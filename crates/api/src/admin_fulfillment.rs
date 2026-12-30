//! Order management in the Admin API (spec §8.3, §10.5-10.7, WP12): status actions, labels
//! and shipments, cancellation, refunds with credit notes, notes, address edits before a label,
//! invoices and labels as short-lived download links (A21), packing slips and label sheets,
//! carrier accounts, and the withdrawals queue (A19).
//!
//! Roles: fulfillment actions (labels, dispatch, delivery, notes) are open to all staff; money
//! (cancel, refunds, withdrawals refunds) needs an admin; carrier credentials an admin with a
//! fresh login (A9).

use axum::Json;
use axum::body::Bytes;
use axum::extract::rejection::{PathRejection, QueryRejection};
use axum::extract::{Path, Query, RawQuery, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use commerce::carriers;
use commerce::checkout::CheckoutAddress;
use commerce::documents::{self, DocumentInput, GeneratedDocument};
use commerce::fulfillment::{self, LabelInput, ShipmentView};
use commerce::invoicing;
use commerce::invoicing::pohoda::{self, PohodaExport};
use commerce::order_edits::{self, Answer, ItemChanges, OrderEditInput, OrderEditPreview};
use commerce::refunds::{self, CancelInput, CancelOutcome, RefundInput, RefundOutcome, RefundPlan};
use commerce::tenancy::Role;
use commerce::withdrawals::export::WithdrawalExport;
use commerce::withdrawals::{self, Withdrawal, WithdrawalFilter, WithdrawalList};
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;
use uuid::Uuid;

use crate::AppState;
use crate::admin::{
    IdParam, IdempotencyHeader, Paging, TenantHeader, csv_file, filter_params, idempotency_key,
    in_tx, parse_json, path_id, query_params,
};
use crate::auth::{Caller, TenantStaff};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(start_processing))
        .routes(routes!(create_label, cancel_label))
        .routes(routes!(label_url))
        .routes(routes!(ship))
        .routes(routes!(deliver))
        .routes(routes!(returned_to_sender))
        .routes(routes!(cancel_order))
        .routes(routes!(add_note))
        .routes(routes!(update_address))
        .routes(routes!(preview_edit))
        .routes(routes!(edit_order))
        .routes(routes!(drop_edit))
        .routes(routes!(preview_refund))
        .routes(routes!(create_refund))
        .routes(routes!(retry_refund))
        .routes(routes!(refund_exception))
        .routes(routes!(invoice_url))
        .routes(routes!(e_invoice))
        .routes(routes!(export_for_pohoda))
        .routes(routes!(create_document))
        .routes(routes!(get_document))
        .routes(routes!(list_withdrawals))
        .routes(routes!(export_withdrawals))
        .routes(routes!(get_withdrawal))
        .routes(routes!(receive_withdrawal))
        .routes(routes!(withdrawal_proof))
        .routes(routes!(refund_withdrawal))
}

pub(crate) fn carriers_of(s: &AppState) -> Result<&carriers::Carriers, Error> {
    s.carriers
        .as_ref()
        .ok_or_else(|| Error::Unavailable("carrier integrations are not configured".into()))
}

// ---------------------------------------------------------------------------------------
// Status actions

/// `confirmed → processing` (packing started).
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/processing",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "invalid_transition", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn start_processing(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        fulfillment::start_processing(tx, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Creates the shipment and its label at the carrier (the order becomes `processing`).
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/shipment",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdParam),
    request_body = LabelInput,
    responses(
        (status = 201, body = ShipmentView),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "order_not_ready | label_exists | label_in_progress | label_unconfirmed | carrier_not_configured | cancelled_label_maybe_paid | cancelled_label_still_valid (`field`: send it as `confirmed_parcel`)", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "carrier_rejected | sender_address_missing | parcel_address_refused | recipient_refused | client_number_refused | carrier_login_refused | carrier_too_busy | pickup_point_closed | point_takes_no_payment | points_not_allowed | cod_currency_refused | cod_over_limit | carrier_refused | polish_phone_needed | polish_postcode_needed | carrier_contract_missing | carrier_payment_due | carrier_bank_account_missing | parcel_too_heavy", body = platform::Problem, content_type = "application/problem+json"),
        (status = 503, description = "the carrier is unavailable", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_label(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<(StatusCode, Json<ShipmentView>), Error> {
    let id = path_id(id)?;
    let input: LabelInput = if body.is_empty() {
        LabelInput::default()
    } else {
        parse_json(&body)?
    };
    let view = fulfillment::create_label(
        &s.db,
        carriers_of(&s)?,
        &s.storage,
        caller.tenant_id,
        caller.actor(),
        id,
        &input,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(view)))
}

/// Voids the shipment before dispatch, and takes the parcel back at a carrier that allows it.
#[utoipa::path(
    delete,
    path = "/admin/v1/orders/{id}/shipment",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204),
        (status = 409, description = "no_shipment | already_shipped | parcel_left_at_carrier | paid_label_left_at_carrier | carrier_state_unknown | cancelled_label_still_valid (these four: cancelled here only)", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn cancel_label(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    let cancelled = in_tx(&s, caller.tenant_id, async |tx| {
        fulfillment::cancel_label(tx, actor, id).await
    })
    .await?;
    if let Some(c) = &s.carriers {
        fulfillment::withdraw_parcel(&s.db, c, caller.tenant_id, &cancelled).await?;
    }
    Ok(StatusCode::NO_CONTENT)
}

/// A 5-minute download link (A21).
#[derive(Serialize, ToSchema)]
pub struct DownloadLink {
    pub url: String,
}

/// The live shipment's label PDF.
#[utoipa::path(
    get,
    path = "/admin/v1/orders/{id}/shipment/label",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = DownloadLink),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn label_url(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<DownloadLink>, Error> {
    let id = path_id(id)?;
    let key = in_tx(&s, caller.tenant_id, async |tx| {
        fulfillment::label_of(tx, id).await?.ok_or(Error::NotFound)
    })
    .await?;
    Ok(Json(DownloadLink {
        url: documents::download_url(&s.storage, &key, "label.pdf").await?,
    }))
}

/// The carrier took the parcel: stock commit, `order.shipped`, shipped email.
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/ship",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204),
        (status = 409, description = "no_shipment | invalid_transition", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn ship(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        fulfillment::ship(tx, &s.public_urls, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The parcel was delivered (manual; tracking does it automatically).
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/deliver",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204),
        (status = 409, description = "no_shipment | invalid_transition", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn deliver(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        fulfillment::deliver(tx, &s.public_urls, actor, id).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// The undelivered parcel is back (merchant-confirmed): restock, order `returned`.
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/returned-to-sender",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 204),
        (status = 409, description = "no_shipment | invalid_transition", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn returned_to_sender(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<StatusCode, Error> {
    caller.require(Role::Admin)?;
    let id = path_id(id)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        fulfillment::returned_to_sender(tx, actor, id, chrono::Utc::now()).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Cancels an order that has not left: stock and coupon released, the customer told; a paid
/// order is refunded in full with a credit note. Admin.
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/cancel",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = CancelInput,
    responses(
        (status = 200, body = CancelOutcome),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "invalid_transition | already_shipped | invoice_pending | payment_in_progress | refund_part_failed | refund_rejected | refund_no_balance | refund_too_late | refund_disputed | refund_look_there | refund_not_there | refund_part_too_early | refund_sent_just_now | parcel_left_at_carrier | paid_label_left_at_carrier | carrier_state_unknown | cancelled_label_still_valid (these four: the order is cancelled)", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn cancel_order(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<CancelOutcome>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let input: CancelInput = if body.is_empty() {
        CancelInput::default()
    } else {
        parse_json(&body)?
    };
    let last_cancelled = || {
        in_tx(&s, staff.tenant_id, async |tx| {
            fulfillment::last_cancelled(tx, id).await
        })
    };
    let before = last_cancelled().await?.map(|p| p.id);
    let outcome = refunds::cancel(
        &s.db,
        &s.checkout.payments,
        &s.public_urls,
        staff.tenant_id,
        &staff.user.user_id,
        id,
        &input,
    )
    .await;
    let withdrawn = async {
        let cancelled = last_cancelled().await?.filter(|p| Some(p.id) != before);
        if let (Some(c), Some(cancelled)) = (&s.carriers, &cancelled) {
            fulfillment::withdraw_parcel(&s.db, c, staff.tenant_id, cancelled).await?;
        }
        Ok::<_, Error>(())
    };
    let withdrawn = withdrawn.await;
    let outcome = outcome?;
    withdrawn?;
    Ok(Json(outcome))
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct OrderNoteInput {
    /// 1-2000 characters, shown on the timeline.
    pub note: String,
}

#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/notes",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdParam),
    request_body = OrderNoteInput,
    responses(
        (status = 204),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn add_note(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let input: OrderNoteInput = parse_json(&body)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        fulfillment::add_note(tx, actor, id, &input.note).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Changes the shipping address before a label exists (same country: M1 has no financial
/// edits, A13).
#[utoipa::path(
    put,
    path = "/admin/v1/orders/{id}/shipping-address",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdParam),
    request_body = CheckoutAddress,
    responses(
        (status = 204),
        (status = 409, description = "address_locked", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn update_address(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<StatusCode, Error> {
    let id = path_id(id)?;
    let input: CheckoutAddress = parse_json(&body)?;
    let actor = caller.actor();
    in_tx(&s, caller.tenant_id, async |tx| {
        fulfillment::update_shipping_address(tx, actor, id, &input).await
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// What a change of the items would cost, without changing the order. Any staff member.
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/edits/preview",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = ItemChanges,
    responses(
        (status = 200, body = OrderEditPreview),
        (status = 409, description = "change_waiting | cash_collected | order_refunded | payment_on_its_way | already_refunded | invoice_pending | refund_pending | refund_part_failed | order_shipped | order_cancelled | payment_exception | payment_window_closed | label_exists | last_item | order_changed | out_of_stock | insufficient_stock | shipping_unavailable | currency_changed | vat_country_changed | charge_not_supported", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "unknown_variant | invalid_quantity | too_many_lines | nothing_to_change", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn preview_edit(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<OrderEditPreview>, Error> {
    let id = path_id(id)?;
    let changes: ItemChanges = parse_json(&body)?;
    Ok(Json(
        order_edits::preview(&s.db, &s.public_urls, staff.tenant_id, id, &changes).await?,
    ))
}

/// A refused change with what it would cost now.
#[derive(Serialize, ToSchema)]
pub struct OutdatedOrderEdit {
    #[serde(flatten)]
    pub problem: platform::Problem,
    /// Only with `order_changed`, and only while the change can still be priced.
    pub preview: Option<OrderEditPreview>,
}

/// Changes the items of an order without a parcel label. The payment request of an unpaid order
/// follows the new total. A change that makes a paid order more expensive waits until the customer
/// pays the difference (`payment.change` of the order); the difference of a cheaper one goes back
/// through the order's payments. Added items get an invoice, removed ones a credit note. Any staff
/// member, an admin when money goes back; needs an `Idempotency-Key`.
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/edits",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdempotencyHeader, IdParam),
    request_body = OrderEditInput,
    responses(
        (status = 200, body = OrderEditPreview),
        (status = 403, description = "insufficient_role", body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "order_changed (with the new preview, unless a named line is gone) | payment_in_progress | bank_account_missing | the reasons of the preview", body = OutdatedOrderEdit, content_type = "application/problem+json"),
        (status = 422, description = "unknown_variant | invalid_quantity | too_many_lines | nothing_to_change | iban_required | invalid_iban", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn edit_order(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, Error> {
    let id = path_id(id)?;
    let input: OrderEditInput = parse_json(&body)?;
    let key = idempotency_key(&headers)?.ok_or(Error::BadRequest {
        code: "idempotency_key_required",
        detail: "send an Idempotency-Key header".into(),
    })?;
    let answer = order_edits::apply(
        &s.db,
        &s.checkout.payments,
        &s.public_urls,
        staff.tenant_id,
        &staff.user.user_id,
        staff.require(Role::Admin).is_ok(),
        id,
        &key,
        &input,
    )
    .await?;
    Ok(match answer {
        Answer::Applied(body) => Json(body).into_response(),
        Answer::Outdated(preview) => (
            StatusCode::CONFLICT,
            [(header::CONTENT_TYPE, platform::error::PROBLEM_CONTENT_TYPE)],
            Json(OutdatedOrderEdit {
                problem: platform::Problem::new(
                    StatusCode::CONFLICT,
                    "order_changed",
                    Some("the order or a price changed; check the new total".into()),
                ),
                preview: Some(*preview),
            }),
        )
            .into_response(),
    })
}

#[derive(serde::Deserialize, IntoParams)]
#[into_params(parameter_in = Path)]
struct EditParam {
    id: Uuid,
    edit: Uuid,
}

/// Drops a change that waits for the customer's payment: its stock is released and the order stays
/// as it is. Any staff member; dropping it again changes nothing.
#[utoipa::path(
    delete,
    path = "/admin/v1/orders/{id}/edits/{edit}",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, EditParam),
    responses(
        (status = 204),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "change_ended | payment_in_progress", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn drop_edit(
    staff: TenantStaff,
    State(s): State<AppState>,
    path: Result<Path<EditParam>, PathRejection>,
) -> Result<StatusCode, Error> {
    let Path(EditParam { id, edit }) = path.map_err(|_| Error::NotFound)?;
    let (payments, actor) = (&s.checkout.payments, &staff.user.user_id);
    order_edits::discard(&s.db, payments, staff.tenant_id, actor, id, edit).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------------------
// Refunds

/// What a refund would return (A15), without refunding.
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/refunds/preview",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    request_body = RefundInput,
    responses(
        (status = 200, body = RefundPlan),
        (status = 422, description = "invalid_refund", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn preview_refund(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    body: Bytes,
) -> Result<Json<RefundPlan>, Error> {
    let id = path_id(id)?;
    let input: RefundInput = parse_json(&body)?;
    Ok(Json(
        in_tx(&s, staff.tenant_id, async |tx| {
            refunds::plan(tx, id, &input).await
        })
        .await?,
    ))
}

/// Refunds lines/quantities and charges of a paid order through its payment method, with a
/// credit note and the refund email. A refund the provider has not confirmed yet is `pending`,
/// without a credit note; the shop goes on asking by itself. Honors `Idempotency-Key`: the same
/// key and body again refund nothing more and return the refund as it is now. Admin.
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/refunds",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdempotencyHeader, IdParam),
    request_body = RefundInput,
    responses(
        (status = 201, body = RefundOutcome),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "idempotency_conflict | nothing_to_refund | invoice_pending | change_waiting | refund_part_failed | refund_rejected | refund_no_balance | refund_too_late | refund_disputed | refund_look_there | refund_not_there | refund_part_too_early | refund_sent_just_now", body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_refund | invalid_iban", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_refund(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<(StatusCode, Json<RefundOutcome>), Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let input: RefundInput = parse_json(&body)?;
    let key = idempotency_key(&headers)?;
    let out = refunds::refund_order(
        &s.db,
        &s.checkout.payments,
        &s.public_urls,
        staff.tenant_id,
        &staff.user.user_id,
        id,
        key.as_deref(),
        &input,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(out)))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
struct RetryQuery {
    /// Only ask the provider what became of the refund: never sends money.
    check: Option<bool>,
}

/// Retries a refund: a pending Stripe refund with the same idempotency key, or the payout of a
/// documented refund whose provider refund failed (no second credit note). Admin.
#[utoipa::path(
    post,
    path = "/admin/v1/refunds/{id}/retry",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam, RetryQuery),
    responses(
        (status = 200, body = commerce::payments::Refund),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "not_retryable | retry_in_progress | refund_look_there | refund_not_there | refund_part_too_early | refund_sent_just_now", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn retry_refund(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
    query: Result<Query<RetryQuery>, QueryRejection>,
) -> Result<Json<commerce::payments::Refund>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let (db, payments, urls) = (&s.db, &s.checkout.payments, &s.public_urls);
    let actor = &staff.user.user_id;
    let refund = if query_params(query)?.check.unwrap_or(false) {
        refunds::check(db, payments, urls, staff.tenant_id, actor, id).await?
    } else {
        refunds::retry(db, payments, urls, staff.tenant_id, actor, id).await?
    };
    Ok(Json(refund))
}

/// Returns late or duplicate payments (A10); the exception is resolved once they are all
/// refunded (repeat to resubmit pending payouts). Admin.
#[utoipa::path(
    post,
    path = "/admin/v1/orders/{id}/exception/refund",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Vec<commerce::payments::Refund>),
        (status = 409, description = "no_open_exception | refund_no_balance | refund_too_late | refund_disputed | refund_look_there | refund_not_there | refund_part_too_early | refund_sent_just_now", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn refund_exception(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Vec<commerce::payments::Refund>>, Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    Ok(Json(
        refunds::refund_exception(
            &s.db,
            &s.checkout.payments,
            &s.public_urls,
            staff.tenant_id,
            &staff.user.user_id,
            id,
        )
        .await?,
    ))
}

/// An invoice or credit note PDF (404 until rendered).
#[utoipa::path(
    get,
    path = "/admin/v1/invoices/{id}/pdf",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = DownloadLink),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn invoice_url(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<DownloadLink>, Error> {
    let id = path_id(id)?;
    let (key, number) = in_tx(&s, caller.tenant_id, async |tx| {
        let (_, doc, key) = invoicing::get(tx, id).await?;
        Ok((key.ok_or(Error::NotFound)?, doc.number))
    })
    .await?;
    Ok(Json(DownloadLink {
        url: documents::download_url(&s.storage, &key, &format!("{number}.pdf")).await?,
    }))
}

/// The Slovak e-invoice (UBL, Peppol BIS Billing 3.0) of an invoice or credit note. The shop
/// sends it through its certified provider.
#[utoipa::path(
    get,
    path = "/admin/v1/invoices/{id}/e-invoice",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, content_type = "application/xml", body = String),
        (status = 404, description = "no such document, or it needs no e-invoice", body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "e_invoice_incomplete", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn e_invoice(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Response, Error> {
    let id = path_id(id)?;
    let (number, xml) = in_tx(&s, caller.tenant_id, async |tx| {
        invoicing::e_invoice(tx, id).await
    })
    .await?;
    Ok(xml_file(&format!("{number}.xml"), xml))
}

fn xml_file(name: &str, xml: Vec<u8>) -> Response {
    let file = format!("attachment; filename=\"{name}\"");
    (
        [
            (header::CONTENT_TYPE, "application/xml"),
            (header::CONTENT_DISPOSITION, file.as_str()),
            (header::CACHE_CONTROL, "no-store"),
        ],
        xml,
    )
        .into_response()
}

/// The invoices and credit notes issued in a period as one POHODA XML file, for the Czech or the
/// Slovak edition by the seller's country. `Content-Disposition` names the file.
/// Owner or admin, signed in within the last 15 minutes (A9); audited.
#[utoipa::path(
    post,
    path = "/admin/v1/invoices/pohoda",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = PohodaExport,
    responses(
        (status = 200, content_type = "application/xml", body = String),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, description = "invalid_period | no_invoices_in_period | too_many_invoices | pohoda_several_companies | pohoda_other_country", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn export_for_pohoda(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let period: PohodaExport = parse_json(&body)?;
    let xml = pohoda::export(&s.db, staff.tenant_id, &staff.user.user_id, &period).await?;
    Ok(xml_file(&period.file_name(), xml))
}

// ---------------------------------------------------------------------------------------
// Packing slips and label sheets

#[derive(Serialize, ToSchema)]
pub struct DocumentRequested {
    pub document: GeneratedDocument,
    /// Orders whose label could not be created (label sheets): `{order_id, error}`.
    pub failures: Vec<LabelFailure>,
}

#[derive(Serialize, ToSchema)]
pub struct LabelFailure {
    pub order_id: Uuid,
    pub error: String,
    pub code: String,
    /// As in the problem of a single label.
    pub field: Option<String>,
}

/// Queues a packing slip or label sheet PDF for up to 100 orders (poll `GET
/// /admin/v1/documents/{id}`). Label sheets first create the missing labels.
#[utoipa::path(
    post,
    path = "/admin/v1/documents",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader),
    request_body = DocumentInput,
    responses(
        (status = 202, body = DocumentRequested),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn create_document(
    caller: Caller,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<(StatusCode, Json<DocumentRequested>), Error> {
    let input: DocumentInput = parse_json(&body)?;
    if input.order_ids.len() > documents::MAX_ORDERS {
        return Err(Error::Validation {
            code: "invalid_document",
            detail: "1-100 orders".into(),
        });
    }
    let mut failures = Vec::new();
    if input.kind == documents::GeneratedKind::Labels {
        let c = carriers_of(&s)?;
        for order in &input.order_ids {
            let needs = in_tx(&s, caller.tenant_id, async |tx| {
                Ok(fulfillment::actions(tx, *order).await?.create_label)
            })
            .await?;
            if !needs {
                continue;
            }
            if let Err(e) = fulfillment::create_label(
                &s.db,
                c,
                &s.storage,
                caller.tenant_id,
                caller.actor(),
                *order,
                &LabelInput::default(),
            )
            .await
            {
                failures.push(LabelFailure {
                    order_id: *order,
                    error: e.to_string(),
                    code: e.code().to_owned(),
                    field: e.problem().field,
                });
            }
        }
    }
    let actor = caller.actor();
    let document = in_tx(&s, caller.tenant_id, async |tx| {
        documents::request(tx, actor, &input).await
    })
    .await?;
    Ok((
        StatusCode::ACCEPTED,
        Json(DocumentRequested { document, failures }),
    ))
}

#[utoipa::path(
    get,
    path = "/admin/v1/documents/{id}",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = GeneratedDocument),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_document(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<GeneratedDocument>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            documents::get(tx, Some(&s.storage), id).await
        })
        .await?,
    ))
}

// ---------------------------------------------------------------------------------------
// Withdrawals (A19)

/// Withdrawals, unsettled ones first, then the soonest refund deadline.
#[utoipa::path(
    get,
    path = "/admin/v1/withdrawals",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, WithdrawalFilter, Paging),
    responses(
        (status = 200, body = WithdrawalList),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn list_withdrawals(
    caller: Caller,
    State(s): State<AppState>,
    filter: RawQuery,
    paging: Result<Query<Paging>, QueryRejection>,
) -> Result<Json<WithdrawalList>, Error> {
    let filter: WithdrawalFilter = filter_params(filter)?;
    let paging = query_params(paging)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            withdrawals::list(tx, &filter, paging.cursor, paging.limit).await
        })
        .await?,
    ))
}

/// Every withdrawal the filter matches as a CSV file (UTF-8), in the words of the admin in
/// `locale`. `Content-Disposition` names the file.
/// Owner or admin, signed in within the last 15 minutes (A9); audited. More than 50 000 rows are refused with
/// `422 too_many_rows`.
#[utoipa::path(
    post,
    path = "/admin/v1/withdrawals/export",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader),
    request_body = WithdrawalExport,
    responses(
        (status = 200, content_type = "text/csv", body = String),
        (status = 401, description = "reauth_required", body = platform::Problem, content_type = "application/problem+json"),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 422, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn export_withdrawals(
    staff: TenantStaff,
    State(s): State<AppState>,
    body: Bytes,
) -> Result<Response, Error> {
    staff.require(Role::Admin)?;
    staff.require_fresh_auth()?;
    let request: WithdrawalExport = parse_json(&body)?;
    let file = withdrawals::export::file_name(request.locale);
    let actor = &staff.user.user_id;
    let csv = withdrawals::export::export(&s.db, staff.tenant_id, actor, &request).await?;
    csv_file(&file, csv)
}

#[utoipa::path(
    get,
    path = "/admin/v1/withdrawals/{id}",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:read"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Withdrawal),
        (status = 404, body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn get_withdrawal(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Withdrawal>, Error> {
    let id = path_id(id)?;
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            withdrawals::get(tx, id).await
        })
        .await?,
    ))
}

/// The returned goods arrived: restocked (A13).
#[utoipa::path(
    post,
    path = "/admin/v1/withdrawals/{id}/receive",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdParam),
    responses(
        (status = 200, body = Withdrawal),
        (status = 409, description = "already_received | invalid_transition", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn receive_withdrawal(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Withdrawal>, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            withdrawals::receive(tx, actor, id).await
        })
        .await?,
    ))
}

/// The customer proved they sent the goods back (the refund may go out before they arrive).
#[utoipa::path(
    post,
    path = "/admin/v1/withdrawals/{id}/proof",
    tag = "fulfillment",
    security(("staff_jwt" = []), ("api_key" = ["orders:write"])),
    params(TenantHeader, IdParam),
    responses((status = 200, body = Withdrawal))
)]
async fn withdrawal_proof(
    caller: Caller,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<Json<Withdrawal>, Error> {
    let id = path_id(id)?;
    let actor = caller.actor();
    Ok(Json(
        in_tx(&s, caller.tenant_id, async |tx| {
            withdrawals::record_proof(tx, actor, id).await
        })
        .await?,
    ))
}

/// Refunds the withdrawn goods (+ shipping when everything was withdrawn). Admin.
#[utoipa::path(
    post,
    path = "/admin/v1/withdrawals/{id}/refund",
    tag = "fulfillment",
    security(("staff_jwt" = [])),
    params(TenantHeader, IdParam),
    responses(
        (status = 201, body = RefundOutcome),
        (status = 403, body = platform::Problem, content_type = "application/problem+json"),
        (status = 409, description = "goods_not_back | already_refunded | nothing_to_refund | invoice_pending | refund_part_failed", body = platform::Problem, content_type = "application/problem+json"),
    )
)]
async fn refund_withdrawal(
    staff: TenantStaff,
    State(s): State<AppState>,
    id: Result<Path<Uuid>, PathRejection>,
) -> Result<(StatusCode, Json<RefundOutcome>), Error> {
    staff.require(Role::Admin)?;
    let id = path_id(id)?;
    let out = withdrawals::refund(
        &s.db,
        &s.checkout.payments,
        &s.public_urls,
        staff.tenant_id,
        &staff.user.user_id,
        id,
    )
    .await?;
    Ok((StatusCode::CREATED, Json(out)))
}
