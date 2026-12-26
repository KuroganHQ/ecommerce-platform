//! Refunds of orders (spec §10.4, A10, A13, A15, A17, A19): by line and quantity plus the
//! shipping and payment fee charges, reversing the persisted allocations (A15, the residual
//! goes to the last units), paid back through the original payment (Stripe via the API with
//! the application fee refunded proportionally; bank transfer and cash on delivery recorded
//! with the customer's IBAN), with a credit note referencing the original invoice (A17).
//!
//! Order of effects: the refund row (with what it covers) is committed first; a Stripe refund
//! is then submitted outside any transaction; once the provider has taken it, the credit note
//! and the refund email follow in one transaction. A rejected refund leaves no credit note and
//! frees its allocations for another try. A refund without an answer stays `pending`: that is an
//! outcome, not an error, and [`FINALIZE_JOB`] goes on asking.
//!
//! Also here: cancelling an order (release stock, refund what was paid) and returning money
//! the order cannot keep (A10 late/duplicate payments).

use std::collections::HashMap;

use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::db::TenantTx;
use platform::queue::{self, NewJob};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::idempotency;
use crate::invoicing::{
    self,
    document::{OrderSource, RefundLine, Reversed, reverse_units},
};
use crate::markets::invalid;
use crate::money::{Currency, Locale, Money, MoneyView};
use crate::notifications::Template;
use crate::order_edits;
use crate::orders::{self, status::OrderCommand};
use crate::payments::provider::ProviderKind;
use crate::payments::{
    self, MethodKind, Payments, Refund, RefundDetails, RefundStatus, Refundable,
};
use crate::pricing::cart::ChargeKind;
use crate::storefront::PublicUrls;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct RefundInput {
    /// Goods to refund: more units of order lines.
    #[serde(default)]
    pub lines: Vec<RefundLine>,
    /// Refund the whole shipping charge.
    #[serde(default)]
    pub shipping: bool,
    /// Refund the whole payment fee.
    #[serde(default)]
    pub payment_fee: bool,
    #[serde(default)]
    pub reason: Option<String>,
    /// Where a bank refund goes (bank transfer, cash on delivery), shown to the person paying it.
    #[serde(default)]
    pub iban: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PlannedLine {
    pub order_line_id: Option<Uuid>,
    /// `goods`, `shipping`, `payment_fee`, `rounding`.
    pub kind: String,
    pub name: String,
    pub quantity: i32,
    pub amount: MoneyView,
}

/// What a refund would return (also the admin preview).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RefundPlan {
    pub lines: Vec<PlannedLine>,
    pub amount: MoneyView,
    /// What the chosen lines and charges cost, when a bank transfer that came in short leaves
    /// less than that to refund.
    pub limited_from: Option<MoneyView>,
    /// Everything the customer paid is refunded after this.
    pub full: bool,
    #[serde(skip)]
    ledger: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RefundOutcome {
    /// `pending` without a `provider_ref`: recorded, but the provider has not confirmed it yet.
    pub refund: Refund,
    pub credit_note_id: Option<Uuid>,
    pub plan: RefundPlan,
}

/// What earlier refunds (not rejected, or with a credit note) already reversed: per order line
/// and per charge.
pub(crate) async fn reversed(
    tx: &mut TenantTx,
    order_id: Uuid,
) -> Result<(HashMap<Uuid, Reversed>, Vec<String>), Error> {
    let rows = sqlx::query_scalar!(
        r#"SELECT lines AS "lines!" FROM refunds
           WHERE order_id = $1 AND lines IS NOT NULL
             AND (status <> 'failed' OR credit_note_id IS NOT NULL)"#,
        order_id
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(tally(&rows))
}

fn tally(ledgers: &[Value]) -> (HashMap<Uuid, Reversed>, Vec<String>) {
    let mut lines: HashMap<Uuid, Reversed> = HashMap::new();
    let mut charges = Vec::new();
    for entry in ledgers.iter().filter_map(Value::as_array).flatten() {
        if let Some(charge) = entry.get("charge").and_then(Value::as_str) {
            charges.push(charge.to_owned());
            continue;
        }
        let Some(id) = entry
            .get("order_line_id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
        else {
            continue;
        };
        let n = |k: &str| entry.get(k).and_then(Value::as_i64).unwrap_or(0);
        let r = lines.entry(id).or_default();
        r.quantity += i32::try_from(n("quantity")).unwrap_or(0);
        r.gross_minor += n("gross_minor");
        r.vat_minor += n("vat_minor");
    }
    (lines, charges)
}

pub(crate) async fn leave_out_refunded(
    tx: &mut TenantTx,
    order_id: Uuid,
    src: &mut OrderSource,
    also: Option<Uuid>,
) -> Result<(), Error> {
    let finalized = sqlx::query_scalar!(
        r#"SELECT lines AS "lines!" FROM refunds
           WHERE order_id = $1 AND lines IS NOT NULL
             AND (id = $2 OR credit_note_id IS NOT NULL
                  OR (status <> 'failed' AND finalized_at IS NOT NULL))"#,
        order_id,
        also
    )
    .fetch_all(&mut **tx)
    .await?;
    let (lines, charges) = tally(&finalized);
    for l in &mut src.lines {
        let done = lines.get(&l.id).copied().unwrap_or_default();
        l.quantity -= done.quantity;
        l.total_minor -= done.gross_minor;
        l.tax_minor -= done.vat_minor;
    }
    src.lines.retain(|l| l.quantity > 0);
    src.charges
        .retain(|c| !charges.iter().any(|done| json!(c.kind) == json!(done)));
    Ok(())
}

/// Plans a refund (A15) without writing anything.
pub async fn plan(
    tx: &mut TenantTx,
    order_id: Uuid,
    input: &RefundInput,
) -> Result<RefundPlan, Error> {
    let src = invoicing::order_source(tx, order_id).await?;
    let loc = Locale::from_tag(&src.locale);
    let money = |m: i64| Money::new(m, src.currency).view(loc);
    let (done, charges_done) = reversed(tx, order_id).await?;
    let mut seen = std::collections::HashSet::new();
    let mut planned = Vec::new();
    let mut ledger = Vec::new();
    for r in &input.lines {
        if !seen.insert(r.order_line_id) {
            return Err(invalid("invalid_refund", "each order line at most once"));
        }
        let l = src
            .lines
            .iter()
            .find(|l| l.id == r.order_line_id)
            .ok_or_else(|| invalid("invalid_refund", "unknown order line"))?;
        let d = done.get(&l.id).copied().unwrap_or_default();
        if r.quantity <= 0 || r.quantity > l.quantity - d.quantity {
            return Err(invalid(
                "invalid_refund",
                format!(
                    "{}: at most {} more unit(s) can be refunded",
                    l.sku,
                    (l.quantity - d.quantity).max(0)
                ),
            ));
        }
        let (gross, vat) = reverse_units(l.quantity, l.total_minor, l.tax_minor, d, r.quantity);
        planned.push(PlannedLine {
            order_line_id: Some(l.id),
            kind: "goods".into(),
            name: l.name.clone(),
            quantity: r.quantity,
            amount: money(gross),
        });
        ledger.push(json!({ "order_line_id": l.id, "quantity": r.quantity,
                            "gross_minor": gross, "vat_minor": vat }));
    }
    let lines_full = src.lines.iter().all(|l| {
        let d = done.get(&l.id).map_or(0, |d| d.quantity);
        let now = input
            .lines
            .iter()
            .find(|r| r.order_line_id == l.id)
            .map_or(0, |r| r.quantity);
        d + now >= l.quantity
    });
    let mut wanted = Vec::new();
    if input.shipping {
        wanted.push(ChargeKind::Shipping);
    }
    if input.payment_fee {
        wanted.push(ChargeKind::PaymentFee);
    }
    let name_of = |k: ChargeKind| match k {
        ChargeKind::Shipping => "shipping",
        ChargeKind::PaymentFee => "payment_fee",
        ChargeKind::Rounding => "rounding",
    };
    for kind in &wanted {
        if charges_done.iter().any(|c| c == name_of(*kind)) {
            return Err(invalid(
                "invalid_refund",
                format!("the {} charge was already refunded", name_of(*kind)),
            ));
        }
    }
    let charges_full = src.charges.iter().all(|c| {
        c.kind == ChargeKind::Rounding
            || wanted.contains(&c.kind)
            || charges_done.iter().any(|d| d == name_of(c.kind))
    });
    let full = lines_full && charges_full;
    for c in &src.charges {
        // Cash rounding goes back with the last refund, so a full refund returns what was paid.
        let include = wanted.contains(&c.kind)
            || (c.kind == ChargeKind::Rounding
                && full
                && !charges_done.iter().any(|d| d == "rounding"));
        if !include {
            continue;
        }
        planned.push(PlannedLine {
            order_line_id: None,
            kind: name_of(c.kind).into(),
            name: c.name.clone(),
            quantity: 1,
            amount: money(c.total_minor),
        });
        ledger.push(
            json!({ "charge": name_of(c.kind), "gross_minor": c.total_minor,
                            "vat_minor": c.tax_minor }),
        );
    }
    let chosen: i64 = planned.iter().map(|l| l.amount.amount_minor).sum();
    if planned.is_empty() {
        return Err(invalid("invalid_refund", "choose what to refund"));
    }
    let short_left = payments::short_left(&payments::refundable(tx, &[order_id]).await?, order_id);
    let amount = short_left.map_or(chosen, |left| chosen.min(left));
    Ok(RefundPlan {
        lines: planned,
        amount: money(amount),
        limited_from: (amount < chosen).then(|| money(chosen)),
        full: full || short_left == Some(amount),
        ledger: Value::Array(ledger),
    })
}

pub(crate) fn clean_iban(iban: Option<&str>) -> Result<Option<String>, Error> {
    match iban.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(None),
        Some(raw) => payments::bank::normalize_iban(raw)
            .map(Some)
            .ok_or_else(|| invalid("invalid_iban", "the IBAN is not valid")),
    }
}

/// Finalizes a refund whose inline completion did not run (a crash after the payout was
/// recorded): payload `{refund_id}`; idempotent.
pub const FINALIZE_JOB: &str = "refunds.finalize";

async fn finalize_later(tx: &mut TenantTx, refund_id: Uuid) -> Result<(), Error> {
    let mut job = NewJob::new(FINALIZE_JOB, json!({ "refund_id": refund_id }));
    job.tenant_id = Some(tx.tenant_id());
    job.run_at = Some(Utc::now() + Duration::minutes(5));
    job.idempotency_key = Some(format!("refund_finalize:{refund_id}"));
    queue::enqueue(&mut **tx, &job).await?;
    Ok(())
}

pub(crate) async fn edit_refund_pending(tx: &mut TenantTx, order_id: Uuid) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM refunds
               WHERE order_id = $1 AND edit_id IS NOT NULL AND status = 'pending') AS "pending!""#,
        order_id
    )
    .fetch_one(&mut **tx)
    .await?)
}

pub(crate) async fn record_edit_refund(
    tx: &mut TenantTx,
    order: &mut orders::OrderRow,
    attempt: Uuid,
    amount_minor: i64,
    reason: &str,
    actor: &str,
    details: &RefundDetails,
) -> Result<Uuid, Error> {
    let reason = Some(reason);
    let (id, _) =
        payments::record_refund(tx, order, attempt, amount_minor, reason, actor, details).await?;
    finalize_later(tx, id).await?;
    Ok(id)
}

pub(crate) async fn per_payment(
    tx: &mut TenantTx,
    order_id: Uuid,
    parts: &[(Option<Uuid>, i64)],
) -> Result<Vec<(Uuid, i64)>, Error> {
    let payments = kept_payments(tx, order_id).await?;
    let bought_later: HashMap<Uuid, Uuid> = sqlx::query!(
        r#"SELECT (l->>'id')::uuid AS "line!", e.paid_attempt_id AS "attempt!"
           FROM order_edits e, jsonb_array_elements(e.after->'lines') l
           WHERE e.order_id = $1 AND e.paid_attempt_id IS NOT NULL
             AND NOT e.before->'lines' @> jsonb_build_array(jsonb_build_object('id', l->'id'))"#,
        order_id
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.line, r.attempt))
    .collect();
    if payments.len() > 1 && parts.iter().any(|(_, amount)| *amount > 0) {
        ensure_no_part_owed(tx, order_id, &payments).await?;
    }
    let first = payments.first().map(|p| p.attempt_id);
    let bought = |line: &Option<Uuid>| line.and_then(|l| bought_later.get(&l).copied()).or(first);
    let mut shares = Vec::new();
    let mut elsewhere = 0;
    for p in &payments {
        let own = parts
            .iter()
            .filter(|(line, _)| bought(line) == Some(p.attempt_id));
        let wanted: i64 = own.map(|(_, amount)| amount).sum();
        let share = wanted.min(p.left());
        elsewhere += wanted - share;
        shares.push((p.attempt_id, share));
    }
    for (p, (_, share)) in payments.iter().zip(&mut shares).rev() {
        let extra = elsewhere.min(p.left() - *share);
        *share += extra;
        elsewhere -= extra;
    }
    shares.retain(|(_, share)| *share > 0);
    Ok(shares)
}

async fn kept_payments(tx: &mut TenantTx, order_id: Uuid) -> Result<Vec<Refundable>, Error> {
    let mut payments = payments::refundable(tx, &[order_id]).await?;
    payments.retain(|p| p.retained);
    Ok(payments)
}

struct FailedPart {
    id: Uuid,
    attempt_id: Uuid,
    amount_minor: i64,
    created_at: DateTime<Utc>,
}

struct FailedParts {
    unpaid: Vec<FailedPart>,
    returned_at_provider: Vec<FailedPart>,
}

async fn failed_parts(tx: &mut TenantTx, order_id: Uuid) -> Result<FailedParts, Error> {
    let failed = sqlx::query_as!(
        FailedPart,
        "SELECT id, attempt_id, amount_minor, created_at FROM refunds r
         WHERE order_id = $1 AND status = 'failed' AND retry_of IS NULL
           AND (credit_note_id IS NOT NULL OR edit_id IS NOT NULL)
           AND NOT EXISTS (SELECT FROM refunds again
               WHERE again.retry_of = r.id AND again.status <> 'failed')
         ORDER BY created_at, id",
        order_id
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut made_at_provider = sqlx::query!(
        "SELECT attempt_id, amount_minor, created_at FROM refunds
         WHERE order_id = $1 AND status = 'succeeded' AND created_by = ANY($2)
         ORDER BY created_at, id",
        order_id,
        &ProviderKind::ALL.map(|p| p.as_str().to_owned())
    )
    .fetch_all(&mut **tx)
    .await?;
    let (returned_at_provider, unpaid) = failed.into_iter().partition(|part| {
        let same = made_at_provider.iter().position(|r| {
            r.attempt_id == part.attempt_id
                && r.amount_minor == part.amount_minor
                && r.created_at > part.created_at
        });
        same.map(|i| made_at_provider.remove(i)).is_some()
    });
    Ok(FailedParts {
        unpaid,
        returned_at_provider,
    })
}

async fn owed_parts(
    tx: &mut TenantTx,
    order_id: Uuid,
    payments: &[Refundable],
) -> Result<Vec<Uuid>, Error> {
    let failed = failed_parts(tx, order_id).await?.unpaid;
    let can_be_retried = |attempt: Uuid, amount: i64| {
        payments
            .iter()
            .any(|p| p.attempt_id == attempt && p.left() >= amount)
    };
    Ok(failed
        .into_iter()
        .filter(|r| can_be_retried(r.attempt_id, r.amount_minor))
        .map(|r| r.id)
        .collect())
}

async fn ensure_no_part_owed(
    tx: &mut TenantTx,
    order_id: Uuid,
    payments: &[Refundable],
) -> Result<(), Error> {
    if !owed_parts(tx, order_id, payments).await?.is_empty() {
        return Err(Error::Conflict {
            code: "refund_part_failed",
            detail: "a part of an earlier refund failed; try that part again first".into(),
        });
    }
    Ok(())
}

/// A recorded refund, not yet paid out and finalized.
pub(crate) struct Prepared {
    refund_id: Uuid,
    manual: bool,
    other_payouts: Vec<Uuid>,
    plan: RefundPlan,
}

/// Records a refund under the (locked) order: checks, plans (A15) and reserves it in the
/// payment ledger, and schedules its finalization as a backstop, all in the caller's
/// transaction. The payout and the credit note follow in [`complete`] after the commit.
pub(crate) async fn prepare(
    tx: &mut TenantTx,
    order: &mut orders::OrderRow,
    actor: &str,
    input: &RefundInput,
    withdrawal_id: Option<Uuid>,
) -> Result<Prepared, Error> {
    let iban = clean_iban(input.iban.as_deref())?;
    let order_id = order.id;
    if !matches!(order.payment_status.as_str(), "paid" | "partially_refunded") {
        return Err(Error::Conflict {
            code: "nothing_to_refund",
            detail: "the order is not paid".into(),
        });
    }
    order_edits::ensure_none_waiting(tx, order_id).await?;
    // The credit note needs the invoice: refuse before any money moves (A17).
    invoicing::ensure_no_invoice_pending(tx, order_id).await?;
    let plan = plan(tx, order_id, input).await?;
    let pieces: Vec<_> = plan
        .lines
        .iter()
        .map(|l| (l.order_line_id, l.amount.amount_minor))
        .collect();
    let back = per_payment(tx, order_id, &pieces).await?;
    let left: i64 = back.iter().map(|(_, amount)| amount).sum();
    let (Some(((attempt, amount), others)), true) =
        (back.split_first(), left == plan.amount.amount_minor)
    else {
        return Err(Error::Conflict {
            code: "nothing_to_refund",
            detail: format!("at most {left} can be refunded"),
        });
    };
    let reason = input.reason.as_deref();
    let details = RefundDetails {
        iban,
        ..RefundDetails::default()
    };
    let main = RefundDetails {
        lines: Some(plan.ledger.clone()),
        withdrawal_id,
        ..details.clone()
    };
    let recorded =
        payments::record_refund(tx, order, *attempt, *amount, reason, actor, &main).await;
    let (refund_id, manual) = match recorded {
        Err(Error::Database(e)) if crate::unique_violation(&e) => {
            return Err(Error::Conflict {
                code: "already_refunded",
                detail: "the withdrawal is being refunded or was refunded".into(),
            });
        }
        other => other?,
    };
    finalize_later(tx, refund_id).await?;
    let details = RefundDetails {
        part_of: Some(refund_id),
        ..details
    };
    let mut other_payouts = Vec::new();
    for (attempt, amount) in others {
        let (id, _) =
            payments::record_refund(tx, order, *attempt, *amount, reason, actor, &details).await?;
        finalize_later(tx, id).await?;
        other_payouts.push(id);
    }
    Ok(Prepared {
        refund_id,
        manual,
        other_payouts,
        plan,
    })
}

/// A rejected payout is an error and leaves no credit note; one the provider has not confirmed is
/// answered as it is, `pending`.
pub(crate) async fn complete(
    db: &sqlx::PgPool,
    payments_cfg: &Payments,
    urls: &PublicUrls,
    tenant_id: Uuid,
    actor: &str,
    prepared: Prepared,
) -> Result<RefundOutcome, Error> {
    let submitted = if prepared.manual {
        None
    } else {
        Some(payments::submit_refund(db, payments_cfg, tenant_id, prepared.refund_id).await)
    };
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let refund = payments::refund_row(&mut tx, prepared.refund_id).await?;
    tx.commit().await?;
    if refund.status == RefundStatus::Pending && refund.provider_ref.is_none() {
        return Ok(RefundOutcome {
            refund,
            credit_note_id: None,
            plan: prepared.plan,
        });
    }
    finalize(db, urls, tenant_id, prepared.refund_id, actor).await?;
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let refund = payments::refund_row(&mut tx, prepared.refund_id).await?;
    tx.commit().await?;
    if refund.status != RefundStatus::Failed {
        for id in prepared.other_payouts {
            if let Err(e) = resume(db, payments_cfg, urls, tenant_id, id).await {
                tracing::warn!(refund = %id, error = %e, "part of a refund not final yet");
            }
        }
        let made = Made {
            refund_id: prepared.refund_id,
            plan: prepared.plan,
        };
        let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
        return as_it_is_now(&mut tx, made).await;
    }
    match submitted {
        Some(Err(e)) => Err(e),
        _ => Err(rejected()),
    }
}

fn rejected() -> Error {
    Error::Conflict {
        code: "refund_rejected",
        detail: "the payment provider rejected the refund".into(),
    }
}

/// Rebuilt from the refund's ledger, so a crash anywhere before is resumed by the
/// [`FINALIZE_JOB`]. A credit note reverses only what its invoice carried. Without an invoice there
/// is none: the invoice issued later leaves the refund out.
pub async fn finalize(
    db: &sqlx::PgPool,
    urls: &PublicUrls,
    tenant_id: Uuid,
    refund_id: Uuid,
    actor: &str,
) -> Result<Option<Uuid>, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let order_id = sqlx::query_scalar!("SELECT order_id FROM refunds WHERE id = $1", refund_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::NotFound)?;
    orders::lock(&mut tx, order_id).await?;
    let r = sqlx::query!(
        "SELECT status, finalized_at, credit_note_id, lines, reason, provider_ref
         FROM refunds WHERE id = $1",
        refund_id
    )
    .fetch_one(&mut *tx)
    .await?;
    if r.finalized_at.is_some() {
        return Ok(r.credit_note_id);
    }
    let finish = async |tx: &mut TenantTx, credit_note: Option<Uuid>| -> Result<(), Error> {
        sqlx::query!(
            "UPDATE refunds SET finalized_at = now(), credit_note_id = coalesce(credit_note_id, $2)
             WHERE id = $1",
            refund_id,
            credit_note
        )
        .execute(&mut **tx)
        .await?;
        sqlx::query!(
            "UPDATE refunds p SET credit_note_id = coalesce(p.credit_note_id, $2),
                 status = CASE WHEN r.status = 'failed' THEN 'failed' ELSE p.status END,
                 finalized_at = CASE WHEN r.status = 'failed' THEN now() ELSE p.finalized_at END
             FROM refunds r WHERE r.id = $1 AND p.part_of = r.id",
            refund_id,
            credit_note
        )
        .execute(&mut **tx)
        .await?;
        Ok(())
    };
    // A payout the provider has not acknowledged yet is not documented as done: its credit
    // note and the withdrawal's completion wait until it is submitted (the backstop job and
    // "retry" submit it).
    if r.status == "pending" && r.provider_ref.is_none() {
        return Err(Error::Unavailable(
            "the refund is recorded, but the payment provider has not confirmed it yet; it is \
             retried automatically"
                .into(),
        ));
    }
    if r.lines.is_none() || r.status == "failed" {
        // A rejected payout (nothing to document) or an amount-only refund.
        finish(&mut tx, None).await?;
        complete_once_paid_out(&mut tx, urls, order_id, refund_id, actor).await?;
        tx.commit().await?;
        return Ok(r.credit_note_id);
    }
    let mut kept = invoicing::order_source(&mut tx, order_id).await?;
    leave_out_refunded(&mut tx, order_id, &mut kept, Some(refund_id)).await?;
    let (reason, now) = (r.reason.as_deref(), Utc::now());
    let credit_note =
        invoicing::issue_credit_notes(&mut tx, order_id, &kept, None, reason, actor, now)
            .await?
            .first()
            .copied();
    finish(&mut tx, credit_note).await?;
    complete_once_paid_out(&mut tx, urls, order_id, refund_id, actor).await?;
    tx.commit().await?;
    Ok(credit_note)
}

pub(crate) async fn way_back(
    tx: &mut TenantTx,
    refunds: &[Uuid],
    iban: Option<&str>,
) -> Result<&'static str, Error> {
    let paid = sqlx::query!(
        "SELECT DISTINCT a.method, a.paid_with FROM refunds r
         JOIN payment_attempts a ON a.id = r.attempt_id
         WHERE r.id = ANY($1) OR r.part_of = ANY($1)",
        refunds
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut ways = std::collections::BTreeSet::new();
    for p in paid {
        ways.insert(MethodKind::parse(&p.method)?.refunded_to(iban, p.paid_with.as_deref()));
    }
    Ok(match ways.pop_first() {
        Some(way) if ways.is_empty() => way,
        _ => "other",
    })
}

async fn complete_once_paid_out(
    tx: &mut TenantTx,
    urls: &PublicUrls,
    order_id: Uuid,
    payout: Uuid,
    actor: &str,
) -> Result<(), Error> {
    let Some(r) = sqlx::query!(
        r#"SELECT r.id, r.status, r.credit_note_id, r.lines AS "ledger!", r.withdrawal_id, r.iban,
                  r.amount_minor + coalesce((SELECT sum(p.amount_minor) FROM refunds p
                      WHERE p.part_of = r.id), 0)::bigint AS "amount_minor!"
           FROM refunds payout
           JOIN refunds first ON first.id = coalesce(payout.retry_of, payout.id)
           JOIN refunds r ON r.id = coalesce(first.part_of, first.id)
           WHERE payout.id = $1 AND r.lines IS NOT NULL
             AND NOT EXISTS (SELECT FROM refunds part
                 WHERE (part.id = r.id OR part.part_of = r.id)
                   AND NOT EXISTS (SELECT FROM refunds done
                       WHERE (done.id = part.id OR done.retry_of = part.id)
                         AND done.status <> 'failed' AND done.finalized_at IS NOT NULL))
             AND NOT EXISTS (SELECT FROM order_events e WHERE e.order_id = r.order_id
                 AND e.kind = 'refunded' AND e.data->>'refund_id' = r.id::text)"#,
        payout
    )
    .fetch_optional(&mut **tx)
    .await?
    else {
        return Ok(());
    };
    let src = invoicing::order_source(tx, order_id).await?;
    let loc = Locale::from_tag(&src.locale);
    let currency = src.currency;
    let money = |m: i64| Money::new(m, currency).format(loc);
    let mut email_lines = Vec::new();
    for entry in r.ledger.as_array().into_iter().flatten() {
        let n = |k: &str| entry.get(k).and_then(Value::as_i64).unwrap_or(0);
        if let Some(charge) = entry.get("charge").and_then(Value::as_str) {
            if let Some(c) = src.charges.iter().find(|c| {
                serde_json::to_value(c.kind)
                    .ok()
                    .as_ref()
                    .and_then(Value::as_str)
                    == Some(charge)
            }) {
                email_lines.push(json!({ "name": c.name, "quantity": 1,
                                         "amount": money(n("gross_minor")) }));
            }
            continue;
        }
        let line_id = entry
            .get("order_line_id")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<Uuid>().ok());
        if let Some(l) = src.lines.iter().find(|l| Some(l.id) == line_id) {
            let q = i32::try_from(n("quantity")).unwrap_or(0);
            email_lines.push(json!({ "name": l.name, "quantity": q,
                                     "amount": money(n("gross_minor")) }));
        }
    }
    orders::event(
        tx,
        order_id,
        "refunded",
        &json!({ "refund_id": r.id, "amount_minor": r.amount_minor, "lines": r.ledger,
                 "credit_note_id": r.credit_note_id, "status": r.status }),
        actor,
    )
    .await?;
    let method = way_back(tx, &[r.id], r.iban.as_deref()).await?;
    orders::mail::send(
        tx,
        urls,
        order_id,
        Template::OrderRefunded,
        json!({ "refund": {
            "amount": money(r.amount_minor),
            "method": method,
            "iban": r.iban.clone().unwrap_or_default(),
            "lines": email_lines,
        } }),
        format!("order_refunded:{}", r.id),
        &[],
    )
    .await?;
    if let Some(w) = r.withdrawal_id {
        crate::withdrawals::complete_refund(tx, w, actor).await?;
    }
    Ok(())
}

#[derive(Serialize, Deserialize)]
struct Made {
    refund_id: Uuid,
    plan: RefundPlan,
}

/// A refund through several payments is as far as its part that is furthest behind: one that
/// failed and was not paid again, then one the provider has not confirmed.
async fn as_it_is_now(tx: &mut TenantTx, made: Made) -> Result<RefundOutcome, Error> {
    let behind = sqlx::query_scalar!(
        "SELECT r.id FROM refunds r
         WHERE (r.id = $1 OR r.part_of = $1 OR r.retry_of IN
                   (SELECT part.id FROM refunds part WHERE part.id = $1 OR part.part_of = $1))
           AND NOT (r.status = 'failed' AND EXISTS (SELECT FROM refunds again
               WHERE again.retry_of = coalesce(r.retry_of, r.id) AND again.status <> 'failed'))
         ORDER BY r.status = 'failed' DESC,
                  r.status = 'pending' AND r.provider_ref IS NULL DESC,
                  r.id = $1 DESC, r.created_at DESC, r.id DESC
         LIMIT 1",
        made.refund_id
    )
    .fetch_one(&mut **tx)
    .await?;
    let refund = payments::refund_row(tx, behind).await?;
    if refund.status == RefundStatus::Failed && behind == made.refund_id {
        return Err(rejected());
    }
    let credit_note_id = sqlx::query_scalar!(
        "SELECT credit_note_id FROM refunds WHERE id = $1",
        made.refund_id
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok(RefundOutcome {
        refund,
        credit_note_id,
        plan: made.plan,
    })
}

/// Refunds part or all of a paid order (see the module docs). The same `key` and input again
/// make no second refund and answer with the first one as it is now.
#[allow(clippy::too_many_arguments)]
pub async fn refund_order(
    db: &sqlx::PgPool,
    payments_cfg: &Payments,
    urls: &PublicUrls,
    tenant_id: Uuid,
    actor: &str,
    order_id: Uuid,
    key: Option<&str>,
    input: &RefundInput,
) -> Result<RefundOutcome, Error> {
    let bad = |e: serde_json::Error| Error::Internal(e.to_string());
    let op = format!("POST /admin/v1/orders/{order_id}/refunds");
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    if let Some(key) = key {
        let hash = idempotency::request_hash(&serde_json::to_vec(input).map_err(bad)?);
        if let Some(stored) = idempotency::begin(&mut tx, &op, key, &hash).await? {
            let made = serde_json::from_value(stored.body).map_err(bad)?;
            return as_it_is_now(&mut tx, made).await;
        }
    }
    let mut order = orders::lock(&mut tx, order_id).await?;
    let prepared = prepare(&mut tx, &mut order, actor, input, None).await?;
    if let Some(key) = key {
        let made = serde_json::to_value(Made {
            refund_id: prepared.refund_id,
            plan: prepared.plan.clone(),
        });
        idempotency::finish(&mut tx, &op, key, 201, &made.map_err(bad)?).await?;
    }
    tx.commit().await?;
    complete(db, payments_cfg, urls, tenant_id, actor, prepared).await
}

pub async fn check(
    db: &sqlx::PgPool,
    payments_cfg: &Payments,
    urls: &PublicUrls,
    tenant_id: Uuid,
    actor: &str,
    refund_id: Uuid,
) -> Result<Refund, Error> {
    let out = payments::check_refund(db, payments_cfg, tenant_id, refund_id).await?;
    finalize(db, urls, tenant_id, refund_id, actor).await?;
    Ok(out)
}

/// Retries a refund: a `pending` refund is resubmitted with the same idempotency key and
/// then finalized; a refund whose payout `failed` after its credit note was issued is paid out
/// again against that credit note (no second accounting correction), and so is the refund of a
/// change of the items, which no other refund can make up for. Every payout of such a
/// chain points to its first refund, and at most one of them may be live (not failed): a
/// second retry while one is pending or succeeded is `409 retry_in_progress`.
pub async fn retry(
    db: &sqlx::PgPool,
    payments_cfg: &Payments,
    urls: &PublicUrls,
    tenant_id: Uuid,
    actor: &str,
    refund_id: Uuid,
) -> Result<Refund, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let order_id = sqlx::query_scalar!("SELECT order_id FROM refunds WHERE id = $1", refund_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(Error::NotFound)?;
    let mut order = orders::lock(&mut tx, order_id).await?;
    let r = sqlx::query!(
        "SELECT attempt_id, amount_minor, status, credit_note_id, iban, reason, retry_of, edit_id
         FROM refunds WHERE id = $1",
        refund_id
    )
    .fetch_one(&mut *tx)
    .await?;
    if r.status == "pending" {
        tx.commit().await?;
        let out = payments::retry_refund(db, payments_cfg, tenant_id, refund_id).await?;
        finalize(db, urls, tenant_id, refund_id, actor).await?;
        return Ok(out);
    }
    if r.status != "failed" || (r.credit_note_id.is_none() && r.edit_id.is_none()) {
        return Err(Error::Conflict {
            code: "not_retryable",
            detail:
                "only pending refunds, or failed payouts of a documented refund, can be retried"
                    .into(),
        });
    }
    let root = r.retry_of.unwrap_or(refund_id);
    let failed = failed_parts(&mut tx, order_id).await?;
    if failed
        .returned_at_provider
        .iter()
        .any(|part| part.id == root)
    {
        let method = payments::attempt(&mut tx, r.attempt_id).await?.method;
        let at = method.provider().map_or("provider's", ProviderKind::name);
        return Err(Error::Conflict {
            code: "not_retryable",
            detail: format!("this money was already returned in the {at} dashboard"),
        });
    }
    let recorded = payments::record_refund(
        &mut tx,
        &mut order,
        r.attempt_id,
        r.amount_minor,
        r.reason.as_deref(),
        actor,
        &RefundDetails {
            lines: None,
            withdrawal_id: None,
            iban: r.iban,
            credit_note_id: r.credit_note_id,
            edit_id: r.edit_id,
            part_of: None,
        },
    )
    .await?;
    let (id, manual) = recorded;
    let linked = sqlx::query!("UPDATE refunds SET retry_of = $2 WHERE id = $1", id, root)
        .execute(&mut *tx)
        .await;
    match linked {
        Err(e) if crate::unique_violation(&e) => {
            return Err(Error::Conflict {
                code: "retry_in_progress",
                detail: "this refund is already being paid out again".into(),
            });
        }
        other => {
            other?;
        }
    }
    // The replacement is submitted below; the backstop resumes it after a crash.
    finalize_later(&mut tx, id).await?;
    tx.commit().await?;
    if manual {
        finalize(db, urls, tenant_id, id, actor).await?;
        let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
        let out = payments::refund_row(&mut tx, id).await?;
        tx.commit().await?;
        return Ok(out);
    }
    let out = payments::submit_refund(db, payments_cfg, tenant_id, id).await?;
    finalize(db, urls, tenant_id, id, actor).await?;
    Ok(out)
}

/// The durable backstop of a refund ([`FINALIZE_JOB`]): a refund left `pending` by a
/// crash before its submission is submitted (or reconciled) first, then the refund is
/// finalized. Without the provider's key or account the job retries rather than finalize an unpaid
/// refund.
pub async fn resume(
    db: &sqlx::PgPool,
    payments_cfg: &Payments,
    urls: &PublicUrls,
    tenant_id: Uuid,
    refund_id: Uuid,
) -> Result<(), Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let r = sqlx::query!(
        "SELECT r.status, r.finalized_at, a.method FROM refunds r
         JOIN payment_attempts a ON a.id = r.attempt_id WHERE r.id = $1",
        refund_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(Error::NotFound)?;
    tx.commit().await?;
    if r.finalized_at.is_some() {
        return Ok(());
    }
    let provider = MethodKind::parse(&r.method)?.provider();
    if provider.is_some() && r.status == "pending" {
        // Submitted (or reconciled): an unknown outcome stays pending for the webhooks, a
        // rejection is `failed`; both are finalized below. Anything else retries the job.
        match payments::retry_refund(db, payments_cfg, tenant_id, refund_id).await {
            Ok(_) | Err(Error::Unavailable(_) | Error::Conflict { .. }) => {}
            Err(e) => return Err(e),
        }
    }
    finalize(db, urls, tenant_id, refund_id, "system").await?;
    Ok(())
}

/// Everything still refundable of an order: all remaining units, and the charges.
pub async fn full_input(tx: &mut TenantTx, order_id: Uuid) -> Result<RefundInput, Error> {
    let src = invoicing::order_source(tx, order_id).await?;
    let (done, charges_done) = reversed(tx, order_id).await?;
    let lines = src
        .lines
        .iter()
        .filter_map(|l| {
            let left = l.quantity - done.get(&l.id).map_or(0, |d| d.quantity);
            (left > 0).then_some(RefundLine {
                order_line_id: l.id,
                quantity: left,
            })
        })
        .collect();
    let has = |k: ChargeKind, name: &str| {
        src.charges.iter().any(|c| c.kind == k) && !charges_done.iter().any(|d| d == name)
    };
    Ok(RefundInput {
        lines,
        shipping: has(ChargeKind::Shipping, "shipping"),
        payment_fee: has(ChargeKind::PaymentFee, "payment_fee"),
        reason: None,
        iban: None,
    })
}

#[derive(Default)]
pub(crate) struct WithdrawalDue {
    pub amount: i64,
    pub refunded_elsewhere: i32,
    pub on_its_way: i32,
    pub failed: i32,
    pub failed_minor: i64,
    pub rest: RefundInput,
}

pub(crate) async fn withdrawals_due(
    tx: &mut TenantTx,
    orders: &[Uuid],
) -> Result<HashMap<Uuid, WithdrawalDue>, Error> {
    let newest_first = sqlx::query!(
        r#"SELECT w.id, w.order_id, array_agg(r.order_line_id) AS "lines!",
                  array_agg(r.quantity) AS "quantities!"
           FROM withdrawals w JOIN return_lines r ON r.withdrawal_id = w.id
           WHERE w.status = 'open' AND w.order_id = ANY($1)
           GROUP BY w.id, w.order_id, w.declared_at
           ORDER BY w.declared_at DESC, w.id DESC"#,
        orders
    )
    .fetch_all(&mut **tx)
    .await?;
    let lines = sqlx::query!(
        "SELECT order_id, id, quantity, total_minor FROM order_lines WHERE order_id = ANY($1)",
        orders
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut charges = sqlx::query!(
        "SELECT order_id, kind, total_minor FROM order_charges WHERE order_id = ANY($1)",
        orders
    )
    .fetch_all(&mut **tx)
    .await?;
    let ledgers = sqlx::query!(
        r#"SELECT r.order_id, r.lines AS "lines!", bool_and(p.succeeded) AS "succeeded!",
                  bool_and(p.live) AS "live!",
                  coalesce(sum(p.amount_minor) FILTER (WHERE NOT p.live), 0)::bigint
                      AS "failed_minor!"
           FROM refunds r CROSS JOIN LATERAL (
               SELECT part.amount_minor,
                      part.status = 'succeeded' OR EXISTS (SELECT FROM refunds again
                          WHERE again.retry_of = part.id AND again.status = 'succeeded')
                          AS succeeded,
                      part.status <> 'failed' OR EXISTS (SELECT FROM refunds again
                          WHERE again.retry_of = part.id AND again.status <> 'failed') AS live
               FROM refunds part WHERE part.id = r.id OR part.part_of = r.id) p
           WHERE r.order_id = ANY($1) AND r.lines IS NOT NULL
             AND (r.status <> 'failed' OR r.credit_note_id IS NOT NULL)
           GROUP BY r.id"#,
        orders
    )
    .fetch_all(&mut **tx)
    .await?;
    let payments = payments::refundable(tx, orders).await?;
    let mut in_newer: HashMap<Uuid, i32> = HashMap::new();
    Ok(newest_first
        .iter()
        .map(|w| {
            let order = &w.order_id;
            let wanted: HashMap<&Uuid, &i32> = w.lines.iter().zip(&w.quantities).collect();
            let of_order = |only: fn(bool, bool) -> bool| {
                let lines: Vec<Value> = ledgers
                    .iter()
                    .filter(|r| r.order_id == *order && only(r.live, r.succeeded))
                    .map(|r| r.lines.clone())
                    .collect();
                tally(&lines)
            };
            let (done, charges_done) = of_order(|_, _| true);
            let (live, live_charges) = of_order(|live, _| live);
            let (succeeded, _) = of_order(|_, succeeded| succeeded);
            let mut amount = 0;
            let mut refunded_elsewhere = 0;
            let mut on_its_way = 0;
            let mut failed = 0;
            let mut failed_minor = 0;
            let mut rest = RefundInput::default();
            let mut nothing_left = true;
            for l in lines.iter().filter(|l| l.order_id == *order) {
                let done = done.get(&l.id).copied().unwrap_or_default();
                let now = wanted.get(&l.id).map_or(0, |q| **q);
                let newer = in_newer.entry(l.id).or_default();
                let open = now + *newer;
                *newer = open;
                let taken = |by: i32| (open - (l.quantity - by)).clamp(0, now);
                let of_line =
                    |t: &HashMap<Uuid, Reversed>| t.get(&l.id).copied().unwrap_or_default();
                let paid_out = of_line(&live);
                let (all, live, returned) = (
                    taken(done.quantity),
                    taken(paid_out.quantity),
                    taken(of_line(&succeeded).quantity),
                );
                refunded_elsewhere += all;
                on_its_way += live - returned;
                failed += all - live;
                let unpaid = done.quantity - paid_out.quantity;
                if unpaid > 0 {
                    failed_minor += (done.gross_minor - paid_out.gross_minor)
                        * i64::from(all - live)
                        / i64::from(unpaid);
                }
                let now = now - all;
                if now > 0 {
                    rest.lines.push(RefundLine {
                        order_line_id: l.id,
                        quantity: now,
                    });
                }
                amount += reverse_units(l.quantity, l.total_minor, 0, done, now).0;
                nothing_left &= done.quantity + now >= l.quantity;
            }
            charges.retain(|c| {
                let refunded = charges_done.contains(&c.kind);
                if c.order_id != *order || !(nothing_left || refunded && failed > 0) {
                    return true;
                }
                if !refunded {
                    amount += c.total_minor;
                    rest.shipping |= c.kind == "shipping";
                    rest.payment_fee |= c.kind == "payment_fee";
                } else if !live_charges.contains(&c.kind) {
                    failed_minor += c.total_minor;
                }
                false
            });
            let short_left = payments::short_left(&payments, *order);
            let due = WithdrawalDue {
                amount: short_left.map_or(amount, |left| amount.min(left)),
                refunded_elsewhere,
                on_its_way,
                failed,
                failed_minor: failed_minor.min(
                    ledgers
                        .iter()
                        .filter(|r| r.order_id == *order)
                        .map(|r| r.failed_minor)
                        .sum(),
                ),
                rest,
            };
            (w.id, due)
        })
        .collect())
}

// ---------------------------------------------------------------------------------------
// Cancellation

#[derive(Debug, Clone, Default, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CancelInput {
    #[serde(default)]
    pub reason: Option<String>,
    /// Bank transfer / COD: where the refund of a paid order goes.
    #[serde(default)]
    pub iban: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct CancelOutcome {
    /// The refund of a paid order (with its credit note).
    pub refund: Option<RefundOutcome>,
}

/// Cancels an order that has not left (A13): open payment attempts end, reserved stock and the
/// coupon are released, a label not yet handed over is voided, the customer is told. A paid
/// order is then refunded in full with a credit note (A17.1).
#[allow(clippy::too_many_arguments)]
pub async fn cancel(
    db: &sqlx::PgPool,
    payments_cfg: &Payments,
    urls: &PublicUrls,
    tenant_id: Uuid,
    actor: &str,
    order_id: Uuid,
    input: &CancelInput,
) -> Result<CancelOutcome, Error> {
    let reason = input
        .reason
        .as_deref()
        .map(str::trim)
        .filter(|r| !r.is_empty());
    if reason.is_some_and(|r| r.chars().count() > 500) {
        return Err(invalid(
            "invalid_cancel",
            "the reason is at most 500 characters",
        ));
    }
    let iban = clean_iban(input.iban.as_deref())?;
    order_edits::drop_waiting(db, payments_cfg, tenant_id, actor, order_id, None).await?;
    let paid_already =
        payments::cancel_or_collect_paid(db, payments_cfg, tenant_id, order_id).await?;
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let mut o = orders::lock(&mut tx, order_id).await?;
    order_edits::ensure_none_waiting(&mut tx, order_id).await?;
    let paid = matches!(o.payment_status.as_str(), "paid" | "partially_refunded");
    invoicing::ensure_no_invoice_pending(&mut tx, order_id).await?;
    let live = sqlx::query!(
        "SELECT id, status FROM shipments WHERE order_id = $1 AND status <> 'cancelled'",
        order_id
    )
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(s) = &live {
        if !matches!(s.status.as_str(), "creating" | "label_created") {
            return Err(Error::Conflict {
                code: "already_shipped",
                detail: "the parcel has left: refund a return instead".into(),
            });
        }
        crate::fulfillment::cancel_label(&mut tx, actor, order_id).await?;
    }
    orders::apply_order(&mut tx, &mut o, OrderCommand::Cancel, actor).await?;
    sqlx::query!(
        "UPDATE payment_attempts SET status = 'expired', completed_at = now(), updated_at = now()
         WHERE order_id = $1 AND status = 'pending'",
        order_id
    )
    .execute(&mut *tx)
    .await?;
    orders::release_stock_and_coupon(&mut tx, &o).await?;
    orders::event(
        &mut tx,
        order_id,
        "cancelled_by_merchant",
        &json!({ "reason": reason }),
        actor,
    )
    .await?;
    crate::audit::record(
        &mut tx,
        actor,
        "order.cancelled",
        "order",
        Some(&order_id.to_string()),
        &json!({ "reason": reason, "refund": paid }),
    )
    .await?;
    platform::queue::publish(
        &mut *tx,
        orders::CANCELLED_EVENT,
        &json!({ "order_id": o.id, "number": o.number.to_string(),
                 "total_minor": o.total_minor, "currency": o.currency }),
    )
    .await?;
    orders::mail::send(
        &mut tx,
        urls,
        order_id,
        Template::OrderCancelled,
        json!({ "reason": "merchant", "refund": paid }),
        format!("order_cancelled:{order_id}"),
        &[],
    )
    .await?;
    // The refund obligation commits with the cancellation (A17.1: a credit note follows).
    let prepared = if paid {
        let mut input = full_input(&mut tx, order_id).await?;
        input.reason = Some(reason.unwrap_or("order cancelled").to_owned());
        input.iban = iban;
        Some(prepare(&mut tx, &mut o, actor, &input, None).await?)
    } else {
        if o.payment_status == "refunded" {
            credit_rest(&mut tx, order_id, reason, actor).await?;
        }
        None
    };
    tx.commit().await?;
    for (payment, message) in &paid_already {
        payments::record_paid(db, tenant_id, payment, message).await?;
    }
    let refund = match prepared {
        Some(p) => Some(complete(db, payments_cfg, urls, tenant_id, actor, p).await?),
        None => None,
    };
    Ok(CancelOutcome { refund })
}

/// Credits what no refund covered, without a payout: all the money of a bank payment that came
/// in short already went back. A card refund can still fail and be made again, with its own
/// credit note.
async fn credit_rest(
    tx: &mut TenantTx,
    order_id: Uuid,
    reason: Option<&str>,
    actor: &str,
) -> Result<(), Error> {
    let rest = full_input(tx, order_id).await?;
    if rest == RefundInput::default() {
        return Ok(());
    }
    let plan = plan(tx, order_id, &rest).await?;
    if plan.limited_from.is_some() {
        let reason = Some(reason.unwrap_or("order cancelled"));
        let kept = invoicing::order_source(tx, order_id).await?.emptied();
        invoicing::issue_credit_notes(tx, order_id, &kept, None, reason, actor, Utc::now()).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// A10 exceptions: money the order cannot keep

pub(crate) async fn exception_money(
    tx: &mut TenantTx,
    orders: &[Uuid],
) -> Result<HashMap<Uuid, orders::ExceptionMoney>, Error> {
    let open = sqlx::query!(
        "SELECT id, status, currency, locale FROM orders
         WHERE id = ANY($1) AND exception IS NOT NULL AND exception_resolved_at IS NULL",
        orders
    )
    .fetch_all(&mut **tx)
    .await?;
    let ids: Vec<Uuid> = open.iter().map(|o| o.id).collect();
    let payments = payments::refundable(tx, &ids).await?;
    open.into_iter()
        .map(|o| {
            let currency = Currency::parse(&o.currency)
                .ok_or_else(|| Error::Internal(format!("stored currency {}", o.currency)))?;
            let extra: Vec<&Refundable> = payments
                .iter()
                .filter(|p| p.order_id == o.id && (o.status == "cancelled" || !p.retained))
                .collect();
            let sum = |of: fn(&Refundable) -> i64| {
                let minor = extra.iter().map(|p| of(p)).sum();
                Money::new(minor, currency).view(Locale::from_tag(&o.locale))
            };
            let money = orders::ExceptionMoney {
                amount: sum(|p| p.received),
                to_return: sum(|p| (p.received - p.reserved).max(0)),
                on_its_way: sum(|p| p.reserved - p.refunded),
                by_hand: extra.iter().any(|p| p.received != p.asked),
            };
            Ok((o.id, money))
        })
        .collect()
}

const FOR_STAFF: [&str; 7] = [
    "refund_no_balance",
    "refund_too_late",
    "refund_disputed",
    "refund_look_there",
    "refund_not_there",
    "refund_part_too_early",
    "refund_sent_just_now",
];

/// Returns late or duplicate payments of an order (amount-only refunds, no credit note: none of
/// that money was invoiced) and resolves its exception once every such payment is fully
/// refunded (succeeded refunds only). Each payout is recorded with its backstop job in one
/// transaction; a repeated call resubmits payouts still pending and returns what failed.
/// `409 no_open_exception` otherwise, or why the provider returns nothing when staff can act on it.
pub async fn refund_exception(
    db: &sqlx::PgPool,
    payments_cfg: &Payments,
    urls: &PublicUrls,
    tenant_id: Uuid,
    actor: &str,
    order_id: Uuid,
) -> Result<Vec<Refund>, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let mut order = orders::lock(&mut tx, order_id).await?;
    let o = sqlx::query!(
        "SELECT exception, status FROM orders WHERE id = $1
             AND exception IS NOT NULL AND exception_resolved_at IS NULL",
        order_id
    )
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| Error::Conflict {
        code: "no_open_exception",
        detail: "the order has no open exception".into(),
    })?;
    let to_return = |p: &&Refundable| o.status == "cancelled" || !p.retained;
    let reason = format!("{} refund", o.exception.as_deref().unwrap_or("exception"));
    let due = payments::refundable(&mut tx, &[order_id]).await?;
    let extra: Vec<Uuid> = due.iter().filter(to_return).map(|p| p.attempt_id).collect();
    let mut submit = Vec::new();
    for p in due.iter().filter(to_return).filter(|p| p.left() > 0) {
        let (id, manual) = payments::record_refund(
            &mut tx,
            &mut order,
            p.attempt_id,
            p.left(),
            Some(&reason),
            actor,
            &RefundDetails::default(),
        )
        .await?;
        finalize_later(&mut tx, id).await?;
        if !manual {
            submit.push(id);
        }
    }
    // Payouts of earlier calls still waiting for the provider are resubmitted too.
    let pending = sqlx::query_scalar!(
        "SELECT r.id FROM refunds r
         WHERE r.order_id = $1 AND r.status = 'pending' AND r.attempt_id = ANY($2)",
        order_id,
        &extra
    )
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    for id in pending {
        if !submit.contains(&id) {
            submit.push(id);
        }
    }
    let mut for_staff = None;
    for id in &submit {
        // An unknown outcome stays pending (webhooks, the backstop); a rejection is `failed`.
        match payments::retry_refund(db, payments_cfg, tenant_id, *id).await {
            Err(Error::Conflict { code, detail }) if FOR_STAFF.contains(&code) => {
                for_staff = Some(Error::Conflict { code, detail });
            }
            Ok(_) | Err(Error::Unavailable(_) | Error::Conflict { .. }) => {}
            Err(e) => return Err(e),
        }
        if let Err(e) = resume(db, payments_cfg, urls, tenant_id, *id).await {
            tracing::info!(refund = %id, error = %e, "exception refund not final yet");
        }
    }
    if let Some(e) = for_staff {
        return Err(e);
    }

    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    orders::lock(&mut tx, order_id).await?;
    let refunds = sqlx::query_scalar!(
        "SELECT id FROM refunds WHERE order_id = $1 AND attempt_id = ANY($2)
         ORDER BY created_at, id",
        order_id,
        &extra
    )
    .fetch_all(&mut *tx)
    .await?;
    let mut out = Vec::with_capacity(refunds.len());
    for id in refunds {
        out.push(payments::refund_row(&mut tx, id).await?);
    }
    // Settled only when every payment to return is covered by succeeded refunds.
    let settled = payments::refundable(&mut tx, &[order_id])
        .await?
        .iter()
        .filter(to_return)
        .all(|p| p.refunded >= p.limit());
    if settled {
        let total: i64 = out
            .iter()
            .filter(|r| r.status == RefundStatus::Succeeded)
            .map(|r| r.amount_minor)
            .sum();
        orders::resolve_exception(
            &mut tx,
            actor,
            order_id,
            &format!("refunded {total} (minor units) to the customer"),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(out)
}

/// The order's refunds, newest last.
pub async fn list(tx: &mut TenantTx, order_id: Uuid) -> Result<Vec<RefundView>, Error> {
    let locale = sqlx::query_scalar!("SELECT locale FROM orders WHERE id = $1", order_id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)?;
    let payments = kept_payments(tx, order_id).await?;
    let owed = owed_parts(tx, order_id, &payments).await?;
    sqlx::query!(
        "SELECT id, amount_minor, currency, status, reason, iban, credit_note_id, withdrawal_id,
                edit_id, created_by, created_at
         FROM refunds WHERE order_id = $1 ORDER BY created_at, id",
        order_id
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| {
        let currency = Currency::parse(&r.currency)
            .ok_or_else(|| Error::Internal(format!("stored currency {}", r.currency)))?;
        Ok(RefundView {
            id: r.id,
            amount: Money::new(r.amount_minor, currency).view(Locale::from_tag(&locale)),
            status: r.status,
            owed: owed.contains(&r.id),
            reason: r.reason,
            iban: r.iban,
            credit_note_id: r.credit_note_id,
            withdrawal_id: r.withdrawal_id,
            edit_id: r.edit_id,
            created_by: r.created_by,
            created_at: r.created_at,
        })
    })
    .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct RefundView {
    pub id: Uuid,
    pub amount: MoneyView,
    /// `pending`, `succeeded`, `failed`.
    pub status: String,
    /// The payout failed and can be tried again: the customer still has to get this money.
    pub owed: bool,
    pub reason: Option<String>,
    /// Bank refunds: the account to pay.
    pub iban: Option<String>,
    pub credit_note_id: Option<Uuid>,
    pub withdrawal_id: Option<Uuid>,
    /// The change of the order's items that gave the money back.
    pub edit_id: Option<Uuid>,
    pub created_by: String,
    pub created_at: chrono::DateTime<Utc>,
}
