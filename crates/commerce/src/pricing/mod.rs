//! Pricing (spec §6, §7.2, §10.1): price lists, gross variant prices, the effective-price
//! timeline with Omnibus references, and the cart pricing engine.

pub mod cart;
pub mod intervals;
pub mod omnibus;

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

pub use cart::{PricedCart, price_cart};
pub use intervals::{Cause, EffectivePrice, Interval, effective_prices};
pub use omnibus::Omnibus;

use crate::audit;
use crate::catalog::I18n;
use crate::catalog::products::ProductStatus;
use crate::markets::{all_bytes, invalid};
use crate::money::Currency;
use intervals::Scope;
use omnibus::{CouponEffect, CouponWindow, UnitDiscount};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PriceList {
    pub id: Uuid,
    #[schema(example = "cz-retail")]
    pub code: String,
    pub name: String,
    pub currency: Currency,
    /// Markets selling from this list.
    pub market_ids: Vec<Uuid>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPriceList {
    /// Lowercase identifier, unique per tenant.
    #[schema(example = "cz-retail")]
    pub code: String,
    #[schema(example = "Česko – maloobchod")]
    pub name: String,
    /// Fixed after creation. Prices are gross (VAT included).
    pub currency: Currency,
    /// Markets that sell from this list (their currency must match).
    #[serde(default)]
    pub market_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PriceListUpdate {
    pub name: String,
    /// The complete set of markets using this list; markets removed from it lose their list.
    pub market_ids: Vec<Uuid>,
}

fn check_name(name: &str) -> Result<(), Error> {
    if name.trim().is_empty() || name.chars().count() > 200 {
        return Err(invalid("invalid_name", "name must be 1-200 characters"));
    }
    Ok(())
}

impl NewPriceList {
    pub fn validate(&self) -> Result<(), Error> {
        let code_ok = all_bytes(&self.code, 1..=32, |b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
        }) && !self.code.starts_with('-');
        if !code_ok {
            return Err(invalid(
                "invalid_code",
                "code must be 1-32 lowercase letters, digits or hyphens",
            ));
        }
        check_name(&self.name)?;
        check_market_ids(&self.market_ids)
    }
}

fn check_market_ids(ids: &[Uuid]) -> Result<(), Error> {
    if ids.len() > 50 {
        return Err(invalid("invalid_market_ids", "at most 50 markets"));
    }
    Ok(())
}

async fn load_list(tx: &mut TenantTx, id: Uuid) -> Result<PriceList, Error> {
    let r = sqlx::query!(
        r#"SELECT id, code, name, currency, created_at, updated_at,
                  ARRAY(SELECT m.id FROM markets m WHERE m.price_list_id = pl.id ORDER BY m.code)
                      AS "market_ids!"
           FROM price_lists pl WHERE id = $1"#,
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    Ok(PriceList {
        id: r.id,
        code: r.code,
        name: r.name,
        currency: intervals_currency(&r.currency)?,
        market_ids: r.market_ids,
        created_at: r.created_at,
        updated_at: r.updated_at,
    })
}

fn intervals_currency(code: &str) -> Result<Currency, Error> {
    Currency::parse(code).ok_or_else(|| Error::Internal(format!("unknown currency {code}")))
}

pub async fn list_price_lists(tx: &mut TenantTx) -> Result<Vec<PriceList>, Error> {
    let ids = sqlx::query_scalar!("SELECT id FROM price_lists ORDER BY code")
        .fetch_all(&mut **tx)
        .await?;
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        out.push(load_list(tx, id).await?);
    }
    Ok(out)
}

pub async fn get_price_list(tx: &mut TenantTx, id: Uuid) -> Result<PriceList, Error> {
    load_list(tx, id).await
}

/// Points exactly `market_ids` at the list (after checking their currency).
async fn attach_markets(
    tx: &mut TenantTx,
    list_id: Uuid,
    currency: Currency,
    market_ids: &[Uuid],
) -> Result<(), Error> {
    let found = sqlx::query!(
        "SELECT id, currency FROM markets WHERE id = ANY($1)",
        market_ids
    )
    .fetch_all(&mut **tx)
    .await?;
    let unique: BTreeSet<&Uuid> = market_ids.iter().collect();
    if found.len() != unique.len() {
        return Err(invalid("unknown_market", "a market does not exist"));
    }
    if found.iter().any(|m| m.currency != currency.code()) {
        return Err(invalid(
            "currency_mismatch",
            "a market's currency differs from the price list currency",
        ));
    }
    sqlx::query!(
        "UPDATE markets SET price_list_id = NULL WHERE price_list_id = $1 AND NOT (id = ANY($2))",
        list_id,
        market_ids
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        "UPDATE markets SET price_list_id = $1 WHERE id = ANY($2)",
        list_id,
        market_ids
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn create_price_list(
    tx: &mut TenantTx,
    actor: &str,
    input: &NewPriceList,
) -> Result<PriceList, Error> {
    input.validate()?;
    let tenant_id = tx.tenant_id();
    let id = sqlx::query_scalar!(
        "INSERT INTO price_lists (id, tenant_id, code, name, currency) VALUES ($1, $2, $3, $4, $5)
         RETURNING id",
        crate::id::new_id(),
        tenant_id,
        input.code,
        input.name.trim(),
        input.currency.code()
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| {
        if crate::unique_violation(&e) {
            Error::Conflict {
                code: "already_exists",
                detail: format!("price list {} already exists", input.code),
            }
        } else {
            e.into()
        }
    })?;
    attach_markets(tx, id, input.currency, &input.market_ids).await?;
    let list = load_list(tx, id).await?;
    audit::record(
        tx,
        actor,
        "price_list.created",
        "price_list",
        Some(&id.to_string()),
        &json!({ "after": list }),
    )
    .await?;
    platform::queue::publish(
        &mut **tx,
        "price_list.created",
        &json!({ "price_list_id": id }),
    )
    .await?;
    Ok(list)
}

async fn list_in(tx: &mut TenantTx, currency: &str) -> Result<Option<Uuid>, Error> {
    let list = sqlx::query_scalar!(
        "SELECT id FROM price_lists WHERE currency = $1 ORDER BY id LIMIT 1",
        currency
    );
    Ok(list.fetch_optional(&mut **tx).await?)
}

pub(crate) async fn start_price_list(
    tx: &mut TenantTx,
    actor: &str,
    market: Uuid,
    currency: &str,
    locale: &str,
) -> Result<(), Error> {
    let Some(currency) = Currency::parse(currency) else {
        return Ok(());
    };
    let code = currency.code();
    if list_in(tx, code).await?.is_some() {
        return Ok(());
    }
    let key = format!("price_list:{}:{code}", tx.tenant_id());
    sqlx::query!("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))", key)
        .execute(&mut **tx)
        .await?;
    if let Some(made_meanwhile) = list_in(tx, code).await? {
        let PriceList {
            name,
            mut market_ids,
            ..
        } = load_list(tx, made_meanwhile).await?;
        market_ids.push(market);
        let shared = PriceListUpdate { name, market_ids };
        update_price_list(tx, actor, made_meanwhile, &shared).await?;
        return Ok(());
    }
    let name = match locale.split('-').next() {
        Some("cs") => format!("Ceník {code}"),
        Some("sk") => format!("Cenník {code}"),
        _ => format!("{code} prices"),
    };
    let list = NewPriceList {
        code: format!("{}-prices", code.to_lowercase()),
        name,
        currency,
        market_ids: vec![market],
    };
    create_price_list(tx, actor, &list).await?;
    Ok(())
}

pub async fn update_price_list(
    tx: &mut TenantTx,
    actor: &str,
    id: Uuid,
    input: &PriceListUpdate,
) -> Result<PriceList, Error> {
    check_name(&input.name)?;
    check_market_ids(&input.market_ids)?;
    let before = load_list(tx, id).await?;
    sqlx::query!(
        "UPDATE price_lists SET name = $2, updated_at = now() WHERE id = $1",
        id,
        input.name.trim()
    )
    .execute(&mut **tx)
    .await?;
    attach_markets(tx, id, before.currency, &input.market_ids).await?;
    let after = load_list(tx, id).await?;
    audit::record(
        tx,
        actor,
        "price_list.updated",
        "price_list",
        Some(&id.to_string()),
        &json!({ "before": before, "after": after }),
    )
    .await?;
    platform::queue::publish(
        &mut **tx,
        "price_list.updated",
        &json!({ "price_list_id": id }),
    )
    .await?;
    Ok(after)
}

// ---------------------------------------------------------------------------------------
// Variant prices

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct VariantPrice {
    pub variant_id: Uuid,
    /// Gross base price in minor units.
    pub amount_minor: i64,
    /// Display-only "was"/recommended price, never a reduction basis (A18).
    pub compare_at_minor: Option<i64>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PriceItem {
    pub variant_id: Uuid,
    pub amount_minor: i64,
    /// Left out: the stored one stays; `null`: it is taken away.
    #[serde(
        default,
        deserialize_with = "crate::sent",
        skip_serializing_if = "Option::is_none"
    )]
    #[schema(value_type = Option<i64>)]
    pub compare_at_minor: Option<Option<i64>>,
}

/// Why the base prices change (recorded on the price intervals).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum PriceChangeReason {
    #[default]
    Base,
    /// Repricing because a VAT rate changed.
    Tax,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PriceUpsert {
    #[serde(default)]
    pub reason: PriceChangeReason,
    /// The prices come from an import: for new prices the history before now is unknown, so
    /// no reduction may be claimed for 30 days (A18).
    #[serde(default)]
    pub imported: bool,
    /// 1-1000 items, one per variant.
    pub items: Vec<PriceItem>,
}

pub const MAX_BULK: usize = 1000;

impl PriceUpsert {
    pub fn validate(&self) -> Result<(), Error> {
        if self.items.is_empty() || self.items.len() > MAX_BULK {
            return Err(invalid(
                "invalid_items",
                format!("items must have 1-{MAX_BULK} entries"),
            ));
        }
        let mut seen = BTreeSet::new();
        for i in &self.items {
            if !seen.insert(i.variant_id) {
                return Err(invalid(
                    "duplicate_variant",
                    format!("variant {} is listed twice", i.variant_id),
                ));
            }
            if !(0..=cart::MAX_AMOUNT).contains(&i.amount_minor) {
                return Err(invalid(
                    "invalid_amount",
                    format!("amount_minor must be 0-{}", cart::MAX_AMOUNT),
                ));
            }
            check_compare_at(i.amount_minor, i.compare_at_minor.flatten())?;
        }
        Ok(())
    }
}

fn check_compare_at(amount_minor: i64, compare_at_minor: Option<i64>) -> Result<(), Error> {
    if compare_at_minor.is_some_and(|c| c <= amount_minor || c > cart::MAX_AMOUNT) {
        return Err(invalid(
            "invalid_compare_at",
            "compare_at_minor must be above amount_minor",
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct VariantPricePage {
    pub currency: Currency,
    pub items: Vec<VariantPrice>,
    /// Pass as `cursor` for the next page; absent on the last page.
    pub next_cursor: Option<Uuid>,
    /// The page's products with all their variants, priced in this list or not; only when asked
    /// for by `products`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub products: Option<Vec<PriceListProduct>>,
    /// All matching products; only on the first page of `products`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub total: Option<i64>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PriceListProduct {
    pub id: Uuid,
    /// Locale -> name.
    pub name: I18n,
    /// Public-bucket key of a small rendition of the picture.
    pub image: Option<String>,
    pub status: ProductStatus,
    pub variants: Vec<PriceListVariant>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PriceListVariant {
    pub id: Uuid,
    pub sku: String,
    /// The names of its option values, in option order; empty without options.
    pub name: Vec<I18n>,
}

pub async fn list_prices(
    tx: &mut TenantTx,
    price_list_id: Uuid,
    cursor: Option<Uuid>,
    limit: i64,
) -> Result<VariantPricePage, Error> {
    if !(1..=MAX_BULK as i64).contains(&limit) {
        return Err(invalid("invalid_limit", "limit must be between 1 and 1000"));
    }
    let list = load_list(tx, price_list_id).await?;
    let mut items = sqlx::query_as!(
        VariantPrice,
        "SELECT variant_id, amount_minor, compare_at_minor, updated_at FROM variant_prices
         WHERE price_list_id = $1 AND ($2::uuid IS NULL OR variant_id > $2)
         ORDER BY variant_id LIMIT $3",
        price_list_id,
        cursor,
        limit + 1
    )
    .fetch_all(&mut **tx)
    .await?;
    let limit = usize::try_from(limit).unwrap_or(MAX_BULK);
    let next_cursor = (items.len() > limit).then(|| items[limit - 1].variant_id);
    items.truncate(limit);
    Ok(VariantPricePage {
        currency: list.currency,
        items,
        next_cursor,
        products: None,
        total: None,
    })
}

/// The products a price list can sell (archived ones left out), newest first and paged by
/// product, with the prices it has for them.
pub async fn list_products(
    tx: &mut TenantTx,
    price_list_id: Uuid,
    q: Option<&str>,
    unpriced: bool,
    cursor: Option<Uuid>,
    limit: i64,
) -> Result<VariantPricePage, Error> {
    if !(1..=100).contains(&limit) {
        return Err(invalid("invalid_limit", "limit must be between 1 and 100"));
    }
    if q.is_some_and(|q| q.trim().chars().count() > 100) {
        return Err(invalid("invalid_query", "q is at most 100 characters"));
    }
    let internal = |e: serde_json::Error| Error::Internal(e.to_string());
    let list = load_list(tx, price_list_id).await?;
    let rows = sqlx::query!(
        r#"SELECT p.id, p.status, count(*) OVER () AS "total!",
                  coalesce((SELECT jsonb_object_agg(t.locale, t.name) FROM product_translations t
                            WHERE t.product_id = p.id), '{}') AS "name!",
                  (SELECT a.variants FROM product_media pm
                       JOIN assets a ON a.id = pm.asset_id AND a.status = 'ready'
                   WHERE pm.product_id = p.id
                   ORDER BY pm.variant_id IS NOT NULL, pm.position LIMIT 1) AS picture
           FROM products p
           WHERE p.status <> 'archived'
             AND ($2::uuid IS NULL OR p.id < $2)
             AND ($3::text IS NULL OR p.id IN (SELECT platform.search_product_ids($3)))
             AND (NOT $4 OR EXISTS (
                 SELECT FROM variants v WHERE v.product_id = p.id AND NOT EXISTS (
                     SELECT FROM variant_prices vp
                     WHERE vp.variant_id = v.id AND vp.price_list_id = $1)))
           ORDER BY p.id DESC LIMIT $5"#,
        price_list_id,
        cursor,
        crate::marketing::subscribers::like_pattern(q),
        unpriced,
        limit + 1
    )
    .fetch_all(&mut **tx)
    .await?;
    let total = rows.first().map_or(0, |r| r.total);
    let limit = usize::try_from(limit).unwrap_or(100);
    let next_cursor = (rows.len() > limit).then(|| rows[limit - 1].id);
    let mut products = rows
        .into_iter()
        .take(limit)
        .map(|r| {
            Ok(PriceListProduct {
                id: r.id,
                name: serde_json::from_value(r.name).map_err(internal)?,
                image: r.picture.and_then(crate::media::thumbnail),
                status: ProductStatus::parse(&r.status),
                variants: Vec::new(),
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let ids: Vec<Uuid> = products.iter().map(|p| p.id).collect();
    for v in sqlx::query!(
        r#"SELECT v.id, v.product_id, v.sku,
                  coalesce((SELECT jsonb_agg(x -> 'name_i18n' ORDER BY o.position)
                            FROM product_options o
                                CROSS JOIN LATERAL jsonb_array_elements(o."values") x
                            WHERE o.product_id = v.product_id
                              AND x ->> 'code' = v.option_values ->> o.code), '[]') AS "name!"
           FROM variants v WHERE v.product_id = ANY($1) ORDER BY v.position"#,
        &ids
    )
    .fetch_all(&mut **tx)
    .await?
    {
        if let Some(p) = products.iter_mut().find(|p| p.id == v.product_id) {
            p.variants.push(PriceListVariant {
                id: v.id,
                sku: v.sku,
                name: serde_json::from_value(v.name).map_err(internal)?,
            });
        }
    }
    let items = sqlx::query_as!(
        VariantPrice,
        "SELECT vp.variant_id, vp.amount_minor, vp.compare_at_minor, vp.updated_at
         FROM variant_prices vp JOIN variants v ON v.id = vp.variant_id
         WHERE vp.price_list_id = $1 AND v.product_id = ANY($2)",
        price_list_id,
        &ids
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(VariantPricePage {
        currency: list.currency,
        items,
        next_cursor,
        products: Some(products),
        total: cursor.is_none().then_some(total),
    })
}

/// Creates or replaces the base prices of up to 1000 variants and recomputes their price
/// timelines (publishing `price.changed` for effective changes). Audited.
pub async fn upsert_prices(
    tx: &mut TenantTx,
    actor: &str,
    price_list_id: Uuid,
    input: &PriceUpsert,
) -> Result<Vec<VariantPrice>, Error> {
    input.validate()?;
    load_list(tx, price_list_id).await?;
    intervals::lock(tx).await?;
    let tenant_id = tx.tenant_id();
    let ids: Vec<Uuid> = input.items.iter().map(|i| i.variant_id).collect();
    let known = sqlx::query_scalar!(
        "SELECT count(*) AS \"n!\" FROM variants WHERE id = ANY($1)",
        &ids
    )
    .fetch_one(&mut **tx)
    .await?;
    if usize::try_from(known).unwrap_or(0) != ids.len() {
        return Err(invalid("unknown_variant", "a variant does not exist"));
    }
    let before: HashMap<Uuid, (i64, Option<i64>)> = sqlx::query!(
        "SELECT variant_id, amount_minor, compare_at_minor FROM variant_prices
         WHERE price_list_id = $1 AND variant_id = ANY($2)",
        price_list_id,
        &ids
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| (r.variant_id, (r.amount_minor, r.compare_at_minor)))
    .collect();
    let amounts: Vec<i64> = input.items.iter().map(|i| i.amount_minor).collect();
    let compare = input
        .items
        .iter()
        .map(|i| {
            let stored = before.get(&i.variant_id).and_then(|b| b.1);
            let compare_at = i.compare_at_minor.unwrap_or(stored);
            check_compare_at(i.amount_minor, compare_at)?;
            Ok(compare_at)
        })
        .collect::<Result<Vec<Option<i64>>, Error>>()?;
    let saved = sqlx::query_as!(
        VariantPrice,
        "INSERT INTO variant_prices (tenant_id, price_list_id, variant_id, amount_minor,
                                     compare_at_minor)
         SELECT $1, $2, v, a, c FROM UNNEST($3::uuid[], $4::bigint[], $5::bigint[]) AS u (v, a, c)
         ON CONFLICT (tenant_id, price_list_id, variant_id) DO UPDATE SET
             amount_minor = EXCLUDED.amount_minor,
             compare_at_minor = EXCLUDED.compare_at_minor,
             updated_at = now()
         RETURNING variant_id, amount_minor, compare_at_minor, updated_at",
        tenant_id,
        price_list_id,
        &ids,
        &amounts,
        &compare as &[Option<i64>]
    )
    .fetch_all(&mut **tx)
    .await?;
    let cause = match input.reason {
        PriceChangeReason::Base => Cause::Base,
        PriceChangeReason::Tax => Cause::Tax,
    };
    intervals::refresh(
        tx,
        &Scope::Variants {
            variant_ids: ids,
            price_list_id: Some(price_list_id),
        },
        cause,
        input.imported,
    )
    .await?;
    let changed: Vec<_> = input
        .items
        .iter()
        .zip(&compare)
        .filter(|(i, compare_at)| {
            before.get(&i.variant_id) != Some(&(i.amount_minor, **compare_at))
        })
        .map(|(i, compare_at)| {
            json!({
                "variant_id": i.variant_id,
                "before": before.get(&i.variant_id).map(|b| json!({"amount_minor": b.0, "compare_at_minor": b.1})),
                "after": {"amount_minor": i.amount_minor, "compare_at_minor": compare_at},
            })
        })
        .collect();
    audit::record(
        tx,
        actor,
        "variant_prices.upserted",
        "price_list",
        Some(&price_list_id.to_string()),
        &json!({ "reason": input.reason, "imported": input.imported, "changes": changed }),
    )
    .await?;
    Ok(saved)
}

/// Removes a variant's price from a list: it is no longer sold there from now on.
pub async fn delete_price(
    tx: &mut TenantTx,
    actor: &str,
    price_list_id: Uuid,
    variant_id: Uuid,
) -> Result<(), Error> {
    intervals::lock(tx).await?;
    let before = sqlx::query!(
        "DELETE FROM variant_prices WHERE price_list_id = $1 AND variant_id = $2
         RETURNING amount_minor, compare_at_minor",
        price_list_id,
        variant_id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    intervals::refresh(
        tx,
        &Scope::Variants {
            variant_ids: vec![variant_id],
            price_list_id: Some(price_list_id),
        },
        Cause::Base,
        false,
    )
    .await?;
    audit::record(
        tx,
        actor,
        "variant_price.deleted",
        "price_list",
        Some(&price_list_id.to_string()),
        &json!({ "variant_id": variant_id, "before": {
            "amount_minor": before.amount_minor, "compare_at_minor": before.compare_at_minor } }),
    )
    .await?;
    Ok(())
}

/// Recomputes the timelines of a product's variants after a catalog change (variants or
/// category membership affect which sales apply).
pub async fn refresh_product(tx: &mut TenantTx, product_id: Uuid) -> Result<(), Error> {
    intervals::lock(tx).await?;
    let variant_ids =
        sqlx::query_scalar!("SELECT id FROM variants WHERE product_id = $1", product_id)
            .fetch_all(&mut **tx)
            .await?;
    intervals::refresh(
        tx,
        &Scope::Variants {
            variant_ids,
            price_list_id: None,
        },
        Cause::Base,
        false,
    )
    .await?;
    Ok(())
}

/// Recomputes all timelines when a live sale targets categories: a category move or delete
/// changes which products those sales reach.
pub async fn refresh_category_sales(tx: &mut TenantTx) -> Result<(), Error> {
    intervals::lock(tx).await?;
    let affected = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM sales WHERE (ends_at IS NULL OR ends_at > now())
                  AND jsonb_array_length(coalesce(targets->'category_ids', '[]')) > 0) AS "x!""#
    )
    .fetch_one(&mut **tx)
    .await?;
    if affected {
        intervals::refresh(tx, &Scope::All, Cause::Base, false).await?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Price history (Admin API) and Omnibus references

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct VariantPriceHistory {
    pub variant_id: Uuid,
    pub sku: String,
    pub price_list_id: Uuid,
    pub currency: Currency,
    /// The current base price entry (absent when the variant is not priced in this list).
    pub price: Option<VariantPrice>,
    /// The Omnibus figures right now.
    pub omnibus: Omnibus,
    /// The full effective-price timeline, oldest first, including scheduled future changes.
    pub intervals: Vec<Interval>,
}

struct PublishedCoupon {
    kind: String,
    value: Option<i64>,
    currency: Option<String>,
    min_subtotal_minor: Option<i64>,
    from: DateTime<Utc>,
    ends_at: Option<DateTime<Utc>>,
}

async fn published_coupons(tx: &mut TenantTx) -> Result<Vec<PublishedCoupon>, Error> {
    Ok(sqlx::query_as!(
        PublishedCoupon,
        "SELECT kind, value, currency, min_subtotal_minor, coalesce(starts_at, created_at) AS \"from!\",
                ends_at
         FROM coupons WHERE published AND kind IN ('percent', 'fixed')"
    )
    .fetch_all(&mut **tx)
    .await?)
}

/// Published coupons' windows for the Omnibus reference (fixed ones only in `currency`).
fn coupon_windows(coupons: &[PublishedCoupon], currency: Currency) -> Vec<CouponWindow> {
    coupons
        .iter()
        .filter_map(|r| {
            let value = r.value?;
            // Amounts in another currency (fixed value, minimum subtotal) do not apply here.
            if r.currency.as_deref().is_some_and(|c| c != currency.code()) {
                return None;
            }
            let discount = if r.kind == "percent" {
                UnitDiscount::Percent {
                    basis_points: u32::try_from(value).ok()?,
                }
            } else {
                UnitDiscount::Fixed {
                    amount_minor: value,
                }
            };
            let effect = CouponEffect {
                discount,
                min_subtotal_minor: r.min_subtotal_minor,
            };
            Some(CouponWindow {
                from: r.from,
                to: r.ends_at,
                effect,
            })
        })
        .collect()
}

/// A variant's selling price in one price list at one instant, with its Omnibus figures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShelfPrice {
    pub amount_minor: i64,
    pub omnibus: Omnibus,
}

/// Effective prices and Omnibus references for many variants of one price list at `at`, in
/// three queries (storefront listings and product pages). Variants without a price in the list
/// are absent from the result: they are not sold there.
pub async fn shelf_prices(
    tx: &mut TenantTx,
    price_list_id: Uuid,
    currency: Currency,
    variant_ids: &[Uuid],
    at: DateTime<Utc>,
) -> Result<HashMap<Uuid, ShelfPrice>, Error> {
    let current = effective_prices(tx, price_list_id, variant_ids, at).await?;
    let on_sale: Vec<Uuid> = current
        .iter()
        .filter(|p| p.cause == Cause::Sale)
        .map(|p| p.variant_id)
        .collect();
    let mut histories: HashMap<Uuid, Vec<Interval>> = HashMap::new();
    if !on_sale.is_empty() {
        // ponytail: whole history of the variants on sale; bound it to the last months if it
        // grows large.
        for r in sqlx::query!(
            "SELECT variant_id, id, amount_minor, valid_from, valid_to, cause, sale_id, imported
             FROM price_intervals WHERE price_list_id = $1 AND variant_id = ANY($2)
             ORDER BY variant_id, valid_from",
            price_list_id,
            &on_sale
        )
        .fetch_all(&mut **tx)
        .await?
        {
            histories.entry(r.variant_id).or_default().push(Interval {
                id: r.id,
                amount_minor: r.amount_minor,
                valid_from: r.valid_from,
                valid_to: r.valid_to,
                cause: Cause::parse(&r.cause),
                sale_id: r.sale_id,
                imported: r.imported,
            });
        }
    }
    let coupons = if on_sale.is_empty() {
        Vec::new()
    } else {
        coupon_windows(&published_coupons(tx).await?, currency)
    };
    Ok(current
        .into_iter()
        .map(|p| {
            let omnibus = match histories.get(&p.variant_id) {
                Some(h) => omnibus::reference(h, &coupons, at),
                None => Omnibus {
                    current_minor: Some(p.amount_minor),
                    ..Omnibus::default()
                },
            };
            (
                p.variant_id,
                ShelfPrice {
                    amount_minor: p.amount_minor,
                    omnibus,
                },
            )
        })
        .collect())
}

/// Price timelines and Omnibus references of a product's variants at `at`, per price list
/// (or only `price_list_id`).
pub async fn price_history(
    tx: &mut TenantTx,
    product_id: Uuid,
    price_list_id: Option<Uuid>,
    at: DateTime<Utc>,
) -> Result<Vec<VariantPriceHistory>, Error> {
    let exists = sqlx::query_scalar!("SELECT id FROM products WHERE id = $1", product_id)
        .fetch_optional(&mut **tx)
        .await?;
    if exists.is_none() {
        return Err(Error::NotFound);
    }
    let pairs = sqlx::query!(
        "SELECT v.id AS variant_id, v.sku, pl.id AS price_list_id, pl.currency
         FROM variants v CROSS JOIN price_lists pl
         WHERE v.product_id = $1 AND ($2::uuid IS NULL OR pl.id = $2)
           AND (EXISTS (SELECT 1 FROM variant_prices vp
                        WHERE vp.variant_id = v.id AND vp.price_list_id = pl.id)
                OR EXISTS (SELECT 1 FROM price_intervals pi
                           WHERE pi.variant_id = v.id AND pi.price_list_id = pl.id))
         ORDER BY v.position, pl.code",
        product_id,
        price_list_id
    )
    .fetch_all(&mut **tx)
    .await?;
    let (variant_ids, price_list_ids): (Vec<Uuid>, Vec<Uuid>) = pairs
        .iter()
        .map(|p| (p.variant_id, p.price_list_id))
        .unzip();
    let mut histories: HashMap<(Uuid, Uuid), Vec<Interval>> = HashMap::new();
    for r in sqlx::query!(
        "SELECT variant_id, price_list_id, id, amount_minor, valid_from, valid_to, cause, sale_id,
                imported
         FROM price_intervals WHERE price_list_id = ANY($1) AND variant_id = ANY($2)
         ORDER BY valid_from",
        &price_list_ids,
        &variant_ids
    )
    .fetch_all(&mut **tx)
    .await?
    {
        histories
            .entry((r.variant_id, r.price_list_id))
            .or_default()
            .push(Interval {
                id: r.id,
                amount_minor: r.amount_minor,
                valid_from: r.valid_from,
                valid_to: r.valid_to,
                cause: Cause::parse(&r.cause),
                sale_id: r.sale_id,
                imported: r.imported,
            });
    }
    let mut prices: HashMap<(Uuid, Uuid), VariantPrice> = sqlx::query!(
        "SELECT price_list_id, variant_id, amount_minor, compare_at_minor, updated_at
         FROM variant_prices WHERE price_list_id = ANY($1) AND variant_id = ANY($2)",
        &price_list_ids,
        &variant_ids
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .map(|r| {
        let price = VariantPrice {
            variant_id: r.variant_id,
            amount_minor: r.amount_minor,
            compare_at_minor: r.compare_at_minor,
            updated_at: r.updated_at,
        };
        ((r.variant_id, r.price_list_id), price)
    })
    .collect();
    let coupons = published_coupons(tx).await?;
    let mut windows: HashMap<Currency, Vec<CouponWindow>> = HashMap::new();
    let mut out = Vec::with_capacity(pairs.len());
    for p in pairs {
        let currency = intervals_currency(&p.currency)?;
        let pair = (p.variant_id, p.price_list_id);
        let history = histories.remove(&pair).unwrap_or_default();
        let price = prices.remove(&pair);
        let windows = windows
            .entry(currency)
            .or_insert_with(|| coupon_windows(&coupons, currency));
        out.push(VariantPriceHistory {
            variant_id: p.variant_id,
            sku: p.sku,
            price_list_id: p.price_list_id,
            currency,
            price,
            omnibus: omnibus::reference(&history, windows, at),
            intervals: history,
        });
    }
    Ok(out)
}
