//! Audit log (spec §5.3): every mutating Admin API call records who changed what, in the same
//! transaction as the change. Append-only for the application role.

pub mod export;
mod words;

use std::collections::BTreeMap;

use chrono::{DateTime, NaiveDate, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use utoipa::openapi::schema::{Object, ObjectBuilder, Type};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::catalog::products::search_pattern;
use crate::content::PageKind;
use crate::list_filter::{check_values, days, page, page_size};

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
            "invoice.exported",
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
            "review.exported",
            "review.replied",
            "review.reply_removed",
        ],
    ),
    (
        AuditArea::Discounts,
        &[
            "coupon.created",
            "coupon.exported",
            "coupon.updated",
            "coupon.deleted",
            "sale.created",
            "sale.exported",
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
            "theme.github_connected",
            "theme.github_disconnected",
            "look.published",
            "look.restored",
            "theme.ai_run_started",
            "theme.ai_run_accepted",
            "theme.ai_run_cancelled",
            "theme.ai_run_discarded",
            "page.created",
            "page.updated",
            "page.deleted",
            "page.published",
            "page.restored",
            "page.taken_down",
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
            "dispatch_calendar.updated",
            "carrier_account.updated",
            "carrier_account.removed",
            "carrier_account.switched_on",
            "carrier_account.switched_off",
            "brand.name_updated",
            "assistant_access.updated",
            "google_sign_in.updated",
            "email_branding.update",
            "email_text.update",
            "email_suppression.add",
            "email_suppression.remove",
            "ad_platform.updated",
            "ecomail.updated",
            "ecomail.removed",
            "ecomail.done_by_hand",
            "heureka_account.updated",
            "search_console.connected",
            "search_console.disconnected",
            "webhook.created",
            "webhook.updated",
            "webhook.deleted",
            "webhook.secret_rotated",
            "webhook.redelivered",
            "api_key.created",
            "api_key.revoked",
            "app.registered",
            "app.updated",
            "app.submitted",
            "app.secret_replaced",
            "app.listed",
            "app.returned",
            "app.suspended",
            "app.allowed_again",
            "app.installed",
            "app.reconnected",
            "app.uninstalled",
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
            "shop_move.created",
            "shop_move.access_changed",
            "shop_move.read",
            "shop_move.write",
            "shop_move.resumed",
            "shop_move.cancelled",
            "shop_move.pictures_retried",
            "shop_move.done",
            "data_export.created",
            "activity.exported",
            "email.exported",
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
    /// Better Auth user id, `key:<id>` for an API key, or `platform` for superadmin operations.
    pub actor: String,
    /// Absent for the platform, automatic changes, API keys and people who left the team.
    pub actor_email: Option<String>,
    /// The name of the API key that made the change.
    pub actor_key: Option<String>,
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
    pub actor_key: Option<String>,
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
    /// All matching entries; only on the first page.
    pub total: Option<i64>,
}

/// Which entries to list or export. Different fields combine with AND, the values of one field with
/// OR.
#[derive(Debug, Clone, Default, Deserialize, IntoParams, ToSchema)]
#[into_params(parameter_in = Query)]
pub struct AuditFilter {
    /// Only changes by any of these. In the query, repeat the key for each value.
    #[serde(default)]
    #[param(max_items = 50)]
    #[schema(max_items = 50)]
    pub actor: Vec<String>,
    /// Any of these. In the query, repeat the key for each value.
    #[serde(default)]
    #[param(max_items = 50)]
    #[schema(max_items = 50)]
    pub area: Vec<AuditArea>,
    /// Text in the change or in the name of its record: an order number, a product name, a SKU
    /// (a whole one finds only its variant), a page title, an email address, a code.
    #[param(max_length = 100)]
    pub q: Option<String>,
    /// Only changes of this day or later.
    pub from: Option<NaiveDate>,
    /// Only changes of this day or earlier.
    pub to: Option<NaiveDate>,
}

struct Matching {
    actors: Vec<String>,
    actions: Vec<String>,
    pattern: Option<String>,
    exact: Option<String>,
    in_json: Option<String>,
    from: Option<DateTime<Utc>>,
    to: Option<DateTime<Utc>>,
}

fn matching(f: &AuditFilter) -> Result<Matching, Error> {
    check_values(&[f.actor.len(), f.area.len()])?;
    let pattern = search_pattern(f.q.as_deref())?;
    let in_json = |p: &str| {
        let q = f.q.as_deref().unwrap_or_default();
        let escaped = q.chars().any(|c| matches!(c, '"' | '\\') || c.is_control());
        if escaped {
            "%".to_owned()
        } else {
            p.to_owned()
        }
    };
    let (from, to) = days(f.from, f.to);
    let asked = ACTIONS.iter().filter(|(area, _)| f.area.contains(area));
    Ok(Matching {
        actors: f.actor.clone(),
        actions: asked
            .flat_map(|(_, actions)| actions.iter().map(|a| (*a).to_owned()))
            .collect(),
        in_json: pattern.as_deref().map(in_json),
        pattern,
        exact: f.q.as_deref().map(|q| q.trim().to_owned()),
        from,
        to,
    })
}

macro_rules! matching_entries {
    ($row:ty, $select:literal, $matching:expr, $tail:literal $(, $arg:expr)*) => {{
        let m: &Matching = $matching;
        sqlx::query_as!(
            $row,
            $select
                + r#" WHERE (cardinality($1::text[]) = 0 OR a.actor = ANY($1))
           AND (cardinality($2::text[]) = 0 OR a.action = ANY($2))
           AND ($3::timestamptz IS NULL OR a.at >= $3) AND ($4::timestamptz IS NULL OR a.at < $4)
           AND ($5::text IS NULL
             OR (a.entity_id ILIKE $5 AND a.entity_id !~ '^[0-9a-f-]{32,}$')
             OR (a.diff::text ILIKE $7 AND EXISTS (
                SELECT FROM jsonb_path_query(a.diff, 'strict $.** ? (@.type() == "string")') v
                WHERE v #>> '{}' ILIKE $5 AND v #>> '{}' !~ '^[0-9a-f-]{32,}$'))
             OR a.entity_id IN (
                WITH products AS (
                    SELECT product_id AS id FROM product_translations WHERE name ILIKE $5),
                skus AS (
                    SELECT id, product_id FROM variants
                    WHERE sku ILIKE $5 AND (lower(sku) = lower($6) OR NOT EXISTS (
                        SELECT 1 FROM variants WHERE lower(sku) = lower($6))))
                SELECT id::text FROM (
                    SELECT id FROM orders WHERE $6 ~ '^[0-9]+$' AND number::text LIKE $5
                    UNION ALL SELECT id FROM products
                    UNION ALL SELECT id FROM variants
                              WHERE product_id IN (SELECT id FROM products)
                    UNION ALL SELECT id FROM reviews WHERE product_id IN (SELECT id FROM products)
                    UNION ALL SELECT id FROM skus
                    UNION ALL SELECT product_id FROM skus
                    UNION ALL SELECT id FROM price_lists WHERE name ILIKE $5
                    UNION ALL SELECT id FROM segments WHERE name ILIKE $5
                    UNION ALL SELECT id FROM campaigns WHERE name ILIKE $5
                    UNION ALL SELECT id FROM experiments WHERE name ILIKE $5
                    UNION ALL SELECT id FROM staff_members WHERE email ILIKE $5
                    UNION ALL SELECT id FROM webhook_subscriptions WHERE url ILIKE $5
                    UNION ALL SELECT id FROM api_keys WHERE name ILIKE $5
                    UNION ALL SELECT page_id FROM page_translations WHERE title ILIKE $5
                    UNION ALL SELECT category_id FROM category_translations
                              WHERE name ILIKE $5) named)) "#
                + $tail,
            &m.actors,
            &m.actions,
            m.from,
            m.to,
            m.pattern.as_deref(),
            m.exact.as_deref(),
            m.in_json.as_deref()
            $(, $arg)*
        )
    }};
}

struct Total {
    n: i64,
}

async fn count(tx: &mut TenantTx, matching: &Matching) -> Result<i64, Error> {
    let counted = matching_entries!(
        Total,
        r#"SELECT count(*) AS "n!" FROM audit_log a"#,
        matching,
        ""
    );
    Ok(counted.fetch_one(&mut **tx).await?.n)
}

struct Row {
    id: Uuid,
    actor: String,
    email: Option<String>,
    key: Option<String>,
    action: String,
    entity: String,
    entity_id: Option<String>,
    diff: Value,
    at: DateTime<Utc>,
}

async fn entries(
    tx: &mut TenantTx,
    matching: &Matching,
    cursor: Option<Uuid>,
    limit: i64,
) -> Result<Vec<AuditEntry>, Error> {
    let rows = matching_entries!(
        Row,
        r#"SELECT a.id, a.actor, s.email AS "email?", k.name AS "key?", a.action, a.entity,
                  a.entity_id, a.diff, a.at
           FROM audit_log a LEFT JOIN staff_members s ON s.user_id = a.actor
           LEFT JOIN api_keys k ON 'key:' || k.id = a.actor"#,
        matching,
        "AND ($8::uuid IS NULL OR a.id < $8) ORDER BY a.id DESC LIMIT $9",
        cursor,
        limit
    )
    .fetch_all(&mut **tx)
    .await?;
    let ids: Vec<Uuid> = rows
        .iter()
        .filter_map(|r| r.entity_id.as_deref()?.parse().ok())
        .collect();
    let records = records(tx, &ids).await?;
    let named = |r: &Row| {
        let id: Uuid = r.entity_id.as_deref()?.parse().ok()?;
        records.get(&id).cloned()
    };
    Ok(rows
        .into_iter()
        .map(|r| AuditEntry {
            record: named(&r),
            id: r.id,
            actor: r.actor,
            actor_email: r.email,
            actor_key: r.key,
            action: r.action,
            entity: r.entity,
            entity_id: r.entity_id,
            diff: r.diff,
            at: r.at,
        })
        .collect())
}

/// Newest first. Ids are UUIDv7, so id order is time order and the last id is the cursor.
pub async fn list(
    tx: &mut TenantTx,
    filter: &AuditFilter,
    cursor: Option<Uuid>,
    limit: Option<i64>,
    with_people: bool,
) -> Result<AuditPage, Error> {
    let limit = page_size(limit)?;
    let matching = matching(filter)?;
    let found = entries(tx, &matching, cursor, limit + 1).await?;
    let (items, next_cursor) = page(found, limit, |e| e.id);
    let total = match (cursor, next_cursor) {
        (Some(_), _) => None,
        (None, None) => i64::try_from(items.len()).ok(),
        (None, Some(_)) => Some(count(tx, &matching).await?),
    };
    Ok(AuditPage {
        items,
        people: if with_people {
            Some(people(tx).await?)
        } else {
            None
        },
        next_cursor,
        total,
    })
}

async fn people(tx: &mut TenantTx) -> Result<Vec<AuditPerson>, sqlx::Error> {
    sqlx::query_as!(
        AuditPerson,
        r#"SELECT a.actor, s.email AS "actor_email?", k.name AS "actor_key?", max(a.at) AS "last_at!"
         FROM audit_log a LEFT JOIN staff_members s ON s.user_id = a.actor
         LEFT JOIN api_keys k ON 'key:' || k.id = a.actor
         GROUP BY a.actor, s.email, k.name ORDER BY s.email NULLS LAST, max(a.at) DESC"#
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
               UNION ALL SELECT id, name, NULL FROM api_keys WHERE id = ANY($1)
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
