//! Audit log (spec §5.3): every mutating Admin API call records who changed what, in the same
//! transaction as the change. Append-only for the application role.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::openapi::schema::{Object, ObjectBuilder, Type};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::catalog::products::search_pattern;
use crate::content::PageKind;

/// Actor recorded for superadmin (CLI) operations.
pub const PLATFORM_ACTOR: &str = "platform";

pub async fn record(
    tx: &mut TenantTx,
    actor: &str,
    action: &str,
    entity: &str,
    entity_id: Option<&str>,
    diff: &Value,
) -> Result<(), sqlx::Error> {
    let tenant_id = tx.tenant_id();
    // Ids from Rust: `Uuid::now_v7` is monotonic within the process, so entries written in the
    // same millisecond keep their order (the SQL default is random within a millisecond).
    sqlx::query!(
        "INSERT INTO audit_log (id, tenant_id, actor, action, entity, entity_id, diff)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
        crate::id::new_id(),
        tenant_id,
        actor,
        action,
        entity,
        entity_id,
        diff
    )
    .execute(&mut **tx)
    .await
    .map(|_| ())
}

/// The part of the admin an action belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum AuditArea {
    Orders,
    Products,
    Customers,
    Marketing,
    Discounts,
    Store,
    Analytics,
    Settings,
    Team,
    Data,
    Assistant,
}

/// Every action the server writes. The API schema lists them, so the admin does not compile
/// until a new one has a sentence.
pub const ACTIONS: &[(AuditArea, &[&str])] = &[
    (
        AuditArea::Orders,
        &[
            "order.address_changed",
            "order.cancelled",
            "order.change_dropped",
            "order.change_expired",
            "order.change_waiting",
            "order.cod_collected",
            "order.cod_delivered",
            "order.cod_remitted",
            "order.created",
            "order.exception_resolved",
            "order.exported",
            "order.items_changed",
            "refund.created",
            "withdrawal.goods_received",
            "withdrawal.exported",
            "cod_report.imported",
            "bank_statement.imported",
            "bank_transaction.assigned",
            "bank_transaction.resolved",
            "bank_transaction.exported",
            "payment_exception.exported",
            "archived_order.exported",
        ],
    ),
    (
        AuditArea::Products,
        &[
            "product.created",
            "product.updated",
            "product.deleted",
            "product.exported",
            "category.created",
            "category.updated",
            "category.moved",
            "category.deleted",
            "collection.created",
            "collection.updated",
            "collection.deleted",
            "parameter.created",
            "parameter.updated",
            "parameter.deleted",
            "inventory.adjusted",
            "inventory.settings_updated",
            "inventory.exported",
            "asset.created",
            "asset.completed",
            "asset.imported",
            "asset.retried",
            "asset.deleted",
        ],
    ),
    (
        AuditArea::Customers,
        &[
            "customer.exported",
            "segment.create",
            "segment.update",
            "segment.delete",
            "subscriber.unsubscribe",
            "subscriber.export",
            "privacy.accessed",
            "privacy.erased",
        ],
    ),
    (
        AuditArea::Marketing,
        &[
            "campaign.create",
            "campaign.update",
            "campaign.delete",
            "campaign.schedule",
            "campaign.cancel",
            "campaign.test_send",
            "flows.configured",
            "flows.run_cancelled",
            "review.moderated",
            "review.replied",
            "review.reply_removed",
        ],
    ),
    (
        AuditArea::Discounts,
        &[
            "coupon.created",
            "coupon.updated",
            "coupon.deleted",
            "sale.created",
            "sale.updated",
            "sale.deleted",
            "price_list.created",
            "price_list.updated",
            "variant_prices.upserted",
            "variant_price.deleted",
        ],
    ),
    (
        AuditArea::Store,
        &[
            "theme.published",
            "theme.rolled_back",
            "theme.revision_created",
            "look.published",
            "look.restored",
            "theme.ai_run_started",
            "theme.ai_run_accepted",
            "theme.ai_run_cancelled",
            "theme.ai_run_discarded",
            "page.created",
            "page.updated",
            "page.deleted",
            "menu.saved",
            "menu.deleted",
            "home.published",
            "home.restored",
            "redirect.created",
            "redirect.updated",
            "redirect.deleted",
            "search.synonyms_updated",
            "search.rebuild_requested",
            "recommendations.settings_updated",
        ],
    ),
    (
        AuditArea::Analytics,
        &[
            "experiment.created",
            "experiment.started",
            "experiment.stopped",
            "experiment.promoted",
            "insight.dismissed",
            "insight.reopened",
        ],
    ),
    (
        AuditArea::Settings,
        &[
            "tenant.created",
            "market.created",
            "market.updated",
            "domain.added",
            "domain.verified",
            "domain.made_main",
            "domain.removed",
            "checkout_origin.history_recorded",
            "checkout_origin.mode_switched",
            "storefront_token.rotated",
            "legal_entity.updated",
            "tax_profile.updated",
            "payment_method.configured",
            "bank_account.configured",
            "stripe_account.created",
            "stripe_account.updated",
            "shipping_method.created",
            "shipping_method.updated",
            "shipping_method.deleted",
            "shipping_method.counter_recording_confirmed",
            "carrier_account.updated",
            "carrier_account.removed",
            "carrier_account.switched_on",
            "carrier_account.switched_off",
            "brand.name_updated",
            "email_branding.update",
            "email_text.update",
            "email_suppression.add",
            "email_suppression.remove",
            "ad_platform.updated",
            "webhook.created",
            "webhook.updated",
            "webhook.deleted",
            "webhook.secret_rotated",
            "webhook.redelivered",
        ],
    ),
    (
        AuditArea::Team,
        &[
            "staff.invited",
            "staff.role_changed",
            "staff.removed",
            "staff.emails_changed",
            "staff.low_stock_limit_changed",
        ],
    ),
    (
        AuditArea::Data,
        &[
            "import.created",
            "import.analyze",
            "import.apply",
            "import.brand_applied",
            "data_import.created",
            "data_import.analyze",
            "data_import.apply",
            "data_export.created",
            "data_export.downloaded",
        ],
    ),
    (
        AuditArea::Assistant,
        &[
            "ai.proposal.accepted",
            "ai.bulk_plan.confirmed",
            "ai.bulk_plan.applied",
            "ai.settings_updated",
            "ai.glossary.updated",
            "ai.quota.set",
        ],
    ),
];

fn action_schema() -> Object {
    ObjectBuilder::new()
        .schema_type(Type::String)
        .enum_values(Some(ACTIONS.iter().flat_map(|(_, a)| a.iter().copied())))
        .build()
}

/// The record an entry is about, as it is now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AuditRecord {
    pub label: String,
    /// The product of a variant or a review.
    pub product_id: Option<Uuid>,
    /// Pages only: a blog post has its own editor.
    pub page_kind: Option<PageKind>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AuditEntry {
    pub id: Uuid,
    /// Better Auth user id, or `platform` for superadmin operations.
    pub actor: String,
    /// Absent for the platform, automatic changes and people who left the team.
    pub actor_email: Option<String>,
    #[schema(schema_with = action_schema)]
    pub action: String,
    pub entity: String,
    pub entity_id: Option<String>,
    /// Absent when the record is gone or its name is only in `diff`.
    pub record: Option<AuditRecord>,
    pub diff: Value,
    pub at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AuditPerson {
    pub actor: String,
    /// Absent as in [`AuditEntry`].
    pub actor_email: Option<String>,
    pub last_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AuditPage {
    pub items: Vec<AuditEntry>,
    /// Everyone with entries in the log, whatever the other filters (`with_people` only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub people: Option<Vec<AuditPerson>>,
    /// Pass as `cursor` for the next (older) page; absent on the last page.
    pub next_cursor: Option<Uuid>,
}

#[derive(Debug, Clone, Default, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AuditFilter {
    /// Only changes by this `actor`.
    pub actor: Option<String>,
    #[param(inline)]
    pub area: Option<AuditArea>,
    /// Text in the change or in the name of its record: an order number, a product name, a SKU
    /// (a whole one finds only its variant), a page title, an email address, a code.
    #[param(max_length = 100)]
    pub q: Option<String>,
    /// Only changes at this moment or later.
    pub from: Option<DateTime<Utc>>,
    /// Only changes before this moment.
    pub to: Option<DateTime<Utc>>,
    /// Also return `people`.
    #[serde(default)]
    pub with_people: bool,
    /// `next_cursor` from the previous page.
    pub cursor: Option<Uuid>,
    /// Page size, 1-100 (default 50).
    pub limit: Option<i64>,
}

pub const MAX_PAGE: i64 = 100;

/// Newest first. Ids are UUIDv7, so id order is time order and the last id is the cursor.
pub async fn list(tx: &mut TenantTx, f: &AuditFilter) -> Result<AuditPage, Error> {
    let limit = f.limit.unwrap_or(50);
    if !(1..=MAX_PAGE).contains(&limit) {
        return Err(Error::Validation {
            code: "invalid_limit",
            detail: format!("limit must be between 1 and {MAX_PAGE}"),
        });
    }
    let actions: Option<Vec<String>> = f.area.map(|area| {
        ACTIONS
            .iter()
            .filter(|(a, _)| *a == area)
            .flat_map(|(_, actions)| actions.iter().map(|a| (*a).to_owned()))
            .collect()
    });
    let pattern = search_pattern(f.q.as_deref())?;
    let mut rows = sqlx::query!(
        r#"SELECT a.id, a.actor, s.email AS "email?", a.action, a.entity, a.entity_id, a.diff, a.at
         FROM audit_log a LEFT JOIN staff_members s ON s.user_id = a.actor
         WHERE ($1::uuid IS NULL OR a.id < $1) AND ($2::text IS NULL OR a.actor = $2)
           AND ($3::text[] IS NULL OR a.action = ANY($3))
           AND ($5::timestamptz IS NULL OR a.at >= $5) AND ($6::timestamptz IS NULL OR a.at < $6)
           AND ($7::text IS NULL OR EXISTS (
                SELECT 1 FROM (
                    SELECT a.entity_id AS value
                    UNION ALL
                    SELECT v #>> '{}' FROM jsonb_path_query(
                        a.diff, 'strict $.** ? (@.type() == "string")') v) texts
                WHERE value ILIKE $7 AND value !~ '^[0-9a-f-]{32,}$')
             OR a.entity_id IN (
                WITH products AS (
                    SELECT product_id AS id FROM product_translations WHERE name ILIKE $7),
                skus AS (
                    SELECT id, product_id FROM variants
                    WHERE sku ILIKE $7 AND (lower(sku) = lower($8) OR NOT EXISTS (
                        SELECT 1 FROM variants WHERE lower(sku) = lower($8))))
                SELECT id::text FROM (
                    SELECT id FROM orders WHERE number::text LIKE $7
                    UNION ALL SELECT id FROM products
                    UNION ALL SELECT id FROM variants
                              WHERE product_id IN (SELECT id FROM products)
                    UNION ALL SELECT id FROM reviews WHERE product_id IN (SELECT id FROM products)
                    UNION ALL SELECT id FROM skus
                    UNION ALL SELECT product_id FROM skus
                    UNION ALL SELECT id FROM price_lists WHERE name ILIKE $7
                    UNION ALL SELECT id FROM segments WHERE name ILIKE $7
                    UNION ALL SELECT id FROM campaigns WHERE name ILIKE $7
                    UNION ALL SELECT id FROM experiments WHERE name ILIKE $7
                    UNION ALL SELECT id FROM staff_members WHERE email ILIKE $7
                    UNION ALL SELECT id FROM webhook_subscriptions WHERE url ILIKE $7
                    UNION ALL SELECT page_id FROM page_translations WHERE title ILIKE $7
                    UNION ALL SELECT category_id FROM category_translations
                              WHERE name ILIKE $7) named))
         ORDER BY a.id DESC
         LIMIT $4"#,
        f.cursor,
        f.actor,
        actions.as_deref(),
        limit + 1,
        f.from,
        f.to,
        pattern,
        f.q.as_deref().map(str::trim)
    )
    .fetch_all(&mut **tx)
    .await?;
    let limit = usize::try_from(limit).unwrap_or(usize::MAX);
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next_cursor = if more {
        rows.last().map(|e| e.id)
    } else {
        None
    };

    let ids: Vec<Uuid> = rows
        .iter()
        .filter_map(|r| r.entity_id.as_deref()?.parse().ok())
        .collect();
    let records = records(tx, &ids).await?;
    let items = rows
        .into_iter()
        .map(|r| AuditEntry {
            record: r
                .entity_id
                .as_deref()
                .and_then(|id| id.parse().ok())
                .and_then(|id: Uuid| records.get(&id).cloned()),
            id: r.id,
            actor: r.actor,
            actor_email: r.email,
            action: r.action,
            entity: r.entity,
            entity_id: r.entity_id,
            diff: r.diff,
            at: r.at,
        })
        .collect();
    let people = if f.with_people {
        Some(people(tx).await?)
    } else {
        None
    };
    Ok(AuditPage {
        items,
        people,
        next_cursor,
    })
}

async fn people(tx: &mut TenantTx) -> Result<Vec<AuditPerson>, sqlx::Error> {
    sqlx::query_as!(
        AuditPerson,
        r#"SELECT a.actor, s.email AS "actor_email?", max(a.at) AS "last_at!"
         FROM audit_log a LEFT JOIN staff_members s ON s.user_id = a.actor
         GROUP BY a.actor, s.email ORDER BY s.email NULLS LAST, max(a.at) DESC"#
    )
    .fetch_all(&mut **tx)
    .await
}

/// Names of the records whose entries do not carry one, in the shop's default language.
async fn records(
    tx: &mut TenantTx,
    ids: &[Uuid],
) -> Result<BTreeMap<Uuid, AuditRecord>, sqlx::Error> {
    Ok(sqlx::query!(
        r#"WITH shop AS (
             SELECT default_locale AS locale FROM markets ORDER BY is_default DESC LIMIT 1)
         SELECT id AS "id!", label AS "label!", product_id,
                (SELECT kind FROM pages WHERE pages.id = r.id) AS page_kind
         FROM (SELECT id, number::text AS label, NULL::uuid AS product_id
               FROM orders WHERE id = ANY($1)
               UNION ALL SELECT id, name, NULL FROM price_lists WHERE id = ANY($1)
               UNION ALL SELECT id, name, NULL FROM segments WHERE id = ANY($1)
               UNION ALL SELECT id, name, NULL FROM campaigns WHERE id = ANY($1)
               UNION ALL SELECT id, name, NULL FROM experiments WHERE id = ANY($1)
               UNION ALL SELECT id, email, NULL FROM staff_members WHERE id = ANY($1)
               UNION ALL SELECT id, url, NULL FROM webhook_subscriptions WHERE id = ANY($1)
               UNION ALL
               SELECT g.id, n.title, NULL FROM pages g CROSS JOIN LATERAL (
                   SELECT title FROM page_translations WHERE page_id = g.id
                   ORDER BY locale = (SELECT locale FROM shop) DESC, locale LIMIT 1) n
               WHERE g.id = ANY($1)
               UNION ALL
               SELECT c.id, n.name, NULL FROM categories c CROSS JOIN LATERAL (
                   SELECT name FROM category_translations WHERE category_id = c.id
                   ORDER BY locale = (SELECT locale FROM shop) DESC, locale LIMIT 1) n
               WHERE c.id = ANY($1)
               UNION ALL
               SELECT p.id, n.name || coalesce(' · ' || p.sku, ''), p.product_id
               FROM (SELECT id, id AS product_id, NULL AS sku FROM products WHERE id = ANY($1)
                     UNION ALL SELECT id, product_id, sku FROM variants WHERE id = ANY($1)
                     UNION ALL SELECT id, product_id, NULL FROM reviews WHERE id = ANY($1)) p
               CROSS JOIN LATERAL (
                   SELECT name FROM product_translations WHERE product_id = p.product_id
                   ORDER BY locale = (SELECT locale FROM shop) DESC, locale LIMIT 1) n) r"#,
        ids
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| {
        (
            r.id,
            AuditRecord {
                label: r.label,
                product_id: r.product_id,
                page_kind: r.page_kind.as_deref().map(PageKind::parse),
            },
        )
    })
    .collect())
}
