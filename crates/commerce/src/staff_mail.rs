use std::ops::Range;

use chrono::{DateTime, NaiveDate, Timelike, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::mail::Stream;
use platform::queue::NewJob;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sqlx::PgPool;
use sqlx::types::Json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::catalog::I18n;
use crate::checkout::{mail_text, order_vars};
use crate::inventory::MAX_QUANTITY;
use crate::invoicing::prague;
use crate::markets::invalid;
use crate::notifications::{self, Brand, Email, Template};
use crate::orders::status::PaymentStatus;
use crate::payments::MethodKind;
use crate::tenancy::Role;
use crate::{audit, orders, staff};

pub const ORDER_JOB: &str = "staff.order_mail";
pub const STOCK_SWEEP_JOB: &str = "staff.stock_sweep";
pub const STOCK_JOB: &str = "staff.stock_mail";
const STOCK_HOURS: Range<u32> = 7..12;
const MAX_STOCK_LINES: i64 = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct StaffEmails {
    /// The daily email names variants with fewer available than this; `null` = only sold-out ones.
    pub low_stock_limit: Option<i32>,
    /// Everyone for an owner or admin; staff see themselves.
    pub items: Vec<StaffEmailSwitches>,
}

/// Which emails a member gets: their own choice, else the default (an owner gets new orders, and
/// stock once the shop has a limit; nobody else gets anything).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct StaffEmailSwitches {
    pub member_id: Uuid,
    pub user_id: String,
    pub email: String,
    pub new_order: bool,
    pub low_stock: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct StaffEmailChange {
    /// Absent = unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub new_order: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub low_stock: Option<bool>,
}

async fn members(tx: &mut TenantTx) -> Result<Vec<StaffEmailSwitches>, Error> {
    Ok(sqlx::query_as!(
        StaffEmailSwitches,
        r#"SELECT m.id AS member_id, m.user_id, m.email,
                  coalesce(m.order_email, m.role = 'owner') AS "new_order!",
                  coalesce(m.stock_email, m.role = 'owner' AND s.low_stock_limit IS NOT NULL)
                      AS "low_stock!"
           FROM staff_members m LEFT JOIN email_settings s ON s.tenant_id = m.tenant_id
           ORDER BY m.created_at, m.id"#
    )
    .fetch_all(&mut **tx)
    .await?)
}

async fn low_stock_limit(tx: &mut TenantTx) -> Result<Option<i32>, Error> {
    Ok(
        sqlx::query_scalar!("SELECT low_stock_limit FROM email_settings")
            .fetch_optional(&mut **tx)
            .await?
            .flatten(),
    )
}

pub async fn get(tx: &mut TenantTx, actor: &str) -> Result<StaffEmails, Error> {
    let everyone = staff::actor_role(tx, actor).await? >= Role::Admin;
    let mut items = members(tx).await?;
    items.retain(|m| everyone || m.user_id == actor);
    Ok(StaffEmails {
        low_stock_limit: low_stock_limit(tx).await?,
        items,
    })
}

pub async fn change(
    tx: &mut TenantTx,
    actor: &str,
    member: Uuid,
    input: &StaffEmailChange,
) -> Result<StaffEmailSwitches, Error> {
    let everyone = staff::actor_role(tx, actor).await? >= Role::Admin;
    let changed = sqlx::query_scalar!(
        "UPDATE staff_members SET order_email = coalesce($2, order_email),
                                  stock_email = coalesce($3, stock_email)
         WHERE id = $1 AND ($4 OR user_id = $5) RETURNING id",
        member,
        input.new_order,
        input.low_stock,
        everyone,
        actor
    )
    .fetch_optional(&mut **tx)
    .await?;
    if changed.is_none() {
        return Err(Error::NotFound);
    }
    audit::record(
        tx,
        actor,
        "staff.emails_changed",
        "staff_member",
        Some(&member.to_string()),
        &json!(input),
    )
    .await?;
    members(tx)
        .await?
        .into_iter()
        .find(|m| m.member_id == member)
        .ok_or(Error::NotFound)
}

fn admin_link(admin: &str, path: &str, tenant: Uuid) -> String {
    format!("{admin}{path}?shop={tenant}")
}

fn announced_by(method: MethodKind) -> &'static str {
    if method.is_online() {
        orders::PAID_EVENT
    } else {
        orders::CREATED_EVENT
    }
}

pub async fn new_order(
    db: &PgPool,
    admin: &str,
    tenant: Uuid,
    order_id: Uuid,
    event: &str,
) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let key = format!("staff_order:{order_id}:");
    if already_mailed(&mut tx, &key).await? {
        return Ok(());
    }
    let recipients: Vec<_> = members(&mut tx)
        .await?
        .into_iter()
        .filter(|m| m.new_order)
        .collect();
    if recipients.is_empty() {
        return Ok(());
    }
    let locale = staff::default_locale(&mut tx).await?;
    let order = orders::view_in(&mut tx, order_id, Some(&locale)).await?;
    if event != announced_by(order.payment.method) {
        return Ok(());
    }
    let payment =
        crate::payments::name_key(order.payment.method, order.payment.paid_with.as_deref());
    let state = match order.payment.status {
        PaymentStatus::Paid => "staff_order.paid",
        _ => "staff_order.unpaid",
    };
    let vars = json!({
        "order": order_vars(&order, admin_link(admin, &format!("/orders/{order_id}"), tenant)),
        "shipping": order.shipping.name,
        "payment": format!("{} ({})", mail_text(&locale, &payment), mail_text(&locale, state)),
        "settings_url": admin_link(admin, "/settings/staff-emails", tenant),
    });
    let brand = Brand::for_admin(&mut tx, &admin_link(admin, "/", tenant)).await?;
    for m in recipients {
        send(
            &mut tx,
            &brand,
            Template::StaffOrder,
            &locale,
            &vars,
            &m.email,
            format!("{key}{}", m.member_id),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn already_mailed(tx: &mut TenantTx, key_prefix: &str) -> Result<bool, Error> {
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT FROM email_messages WHERE starts_with(idempotency_key, $1))
               AS "x!""#,
        key_prefix
    )
    .fetch_one(&mut **tx)
    .await?)
}

async fn send(
    tx: &mut TenantTx,
    brand: &Brand,
    template: Template,
    locale: &str,
    vars: &Value,
    to: &str,
    idempotency_key: String,
) -> Result<(), Error> {
    notifications::enqueue(
        tx,
        brand,
        Email {
            template,
            stream: Stream::Transactional,
            to,
            locale,
            vars: vars.clone(),
            idempotency_key,
            sensitive: false,
        },
    )
    .await?;
    Ok(())
}

pub(crate) async fn delivery_refusal(
    tx: &mut TenantTx,
    to: &str,
) -> Result<Option<&'static str>, Error> {
    let member = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT FROM staff_members WHERE email = $1) AS "x!""#,
        to
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok((!member).then_some("no longer staff"))
}

pub async fn set_low_stock_limit(
    tx: &mut TenantTx,
    actor: &str,
    limit: Option<i32>,
) -> Result<Option<i32>, Error> {
    if limit.is_some_and(|n| !(1..=MAX_QUANTITY).contains(&n)) {
        return Err(invalid(
            "invalid_quantity",
            "the limit must be between 1 and 1000000",
        ));
    }
    if low_stock_limit(tx).await? != limit {
        sqlx::query!("DELETE FROM stock_alerts")
            .execute(&mut **tx)
            .await?;
    }
    sqlx::query!(
        "INSERT INTO email_settings (tenant_id, low_stock_limit) VALUES ($1, $2)
         ON CONFLICT (tenant_id) DO UPDATE SET low_stock_limit = EXCLUDED.low_stock_limit,
             updated_at = now()",
        tx.tenant_id(),
        limit
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "staff.low_stock_limit_changed",
        "low_stock_limit",
        None,
        &json!({ "low_stock_limit": limit }),
    )
    .await?;
    Ok(limit)
}

pub fn morning_stock_job(tenant: Uuid, now: DateTime<Utc>) -> Option<NewJob<'static>> {
    let local = prague::local(now);
    if !STOCK_HOURS.contains(&local.hour()) {
        return None;
    }
    let day = local.date();
    let mut job = NewJob::new(STOCK_JOB, json!({ "day": day }));
    job.tenant_id = Some(tenant);
    job.idempotency_key = Some(format!("{STOCK_JOB}:{tenant}:{day}"));
    Some(job)
}

pub async fn stock(db: &PgPool, admin: &str, tenant: Uuid, day: NaiveDate) -> Result<(), Error> {
    let mut tx = tenant_tx(db, tenant).await?;
    let key = format!("staff_stock:{day}:");
    if already_mailed(&mut tx, &key).await? {
        return Ok(());
    }
    let recipients: Vec<_> = members(&mut tx)
        .await?
        .into_iter()
        .filter(|m| m.low_stock)
        .collect();
    if recipients.is_empty() {
        sqlx::query!("DELETE FROM stock_alerts")
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        return Ok(());
    }
    let locale = staff::default_locale(&mut tx).await?;
    let limit = low_stock_limit(&mut tx).await?;
    let rows = sqlx::query!(
        r#"WITH short AS (
               SELECT v.id, v.product_id, v.sku, v.option_values, s.available,
                      s.available <= 0 AS sold_out
               FROM variants v
               JOIN products p ON p.id = v.product_id AND p.status = 'active'
               LEFT JOIN inventory_levels l ON l.variant_id = v.id
               CROSS JOIN LATERAL (SELECT coalesce(l.on_hand - l.reserved, 0) AS available) s
               WHERE coalesce(l.track, true) AND s.available < coalesce($2::int, 1)
           ), restocked AS (
               DELETE FROM stock_alerts a WHERE NOT EXISTS (SELECT FROM short WHERE id = a.variant_id)
           ), remembered AS (
               INSERT INTO stock_alerts (tenant_id, variant_id, sold_out)
               SELECT $1, id, sold_out FROM short
               ON CONFLICT (tenant_id, variant_id) DO UPDATE SET sold_out = EXCLUDED.sold_out
           )
           SELECT n.sku, n.available AS "available!", n.sold_out AS "sold_out!",
                  count(*) OVER () AS "total!",
                  coalesce((SELECT jsonb_object_agg(t.locale, t.name) FROM product_translations t
                            WHERE t.product_id = n.product_id), '{}') AS "name!: Json<I18n>",
                  coalesce((SELECT jsonb_agg(x -> 'name_i18n' ORDER BY o.position)
                            FROM product_options o CROSS JOIN LATERAL jsonb_array_elements(o."values") x
                            WHERE o.product_id = n.product_id
                              AND x ->> 'code' = n.option_values ->> o.code), '[]')
                      AS "options!: Json<Vec<I18n>>"
           FROM short n LEFT JOIN stock_alerts a ON a.variant_id = n.id
           WHERE a.variant_id IS NULL OR (n.sold_out AND NOT a.sold_out)
           ORDER BY n.sold_out DESC, n.sku LIMIT $3"#,
        tenant,
        limit,
        MAX_STOCK_LINES
    )
    .fetch_all(&mut *tx)
    .await?;
    if let Some(total) = rows.first().map(|r| r.total) {
        let text = |names: &I18n| {
            let name = names.get(&locale).or_else(|| names.values().next());
            name.cloned().unwrap_or_default()
        };
        let lines = |sold_out: bool| -> Vec<Value> {
            rows.iter()
                .filter(|r| r.sold_out == sold_out)
                .map(|r| {
                    let options: Vec<String> = r.options.iter().map(text).collect();
                    json!({
                        "name": text(&r.name),
                        "detail": options.join(" / "),
                        "sku": r.sku,
                        "available": r.available,
                    })
                })
                .collect()
        };
        let vars = json!({
            "sold_out": lines(true),
            "low": lines(false),
            "limit": limit,
            "more": total - i64::try_from(rows.len()).unwrap_or(total),
            "url": admin_link(admin, "/inventory", tenant),
            "settings_url": admin_link(admin, "/settings/staff-emails", tenant),
        });
        let brand = Brand::for_admin(&mut tx, &admin_link(admin, "/", tenant)).await?;
        for m in recipients {
            send(
                &mut tx,
                &brand,
                Template::StaffStock,
                &locale,
                &vars,
                &m.email,
                format!("{key}{}", m.member_id),
            )
            .await?;
        }
    }
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stock_job_is_queued_once_on_a_prague_morning() {
        let shop = Uuid::from_u128(7);
        let key = |at: &str| {
            let now = at.parse().unwrap();
            morning_stock_job(shop, now)
                .map(|j| (j.idempotency_key.unwrap(), j.payload["day"].clone()))
        };
        let morning = |day: &str| Some((format!("staff.stock_mail:{shop}:{day}"), json!(day)));
        assert_eq!(key("2026-07-01T04:59:00Z"), None);
        assert_eq!(key("2026-07-01T05:00:00Z"), morning("2026-07-01"));
        assert_eq!(key("2026-07-01T09:59:00Z"), morning("2026-07-01"));
        assert_eq!(key("2026-07-01T10:00:00Z"), None);
        assert_eq!(key("2026-12-01T05:59:00Z"), None);
        assert_eq!(key("2026-12-01T06:00:00Z"), morning("2026-12-01"));
    }
}
