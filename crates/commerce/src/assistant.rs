use chrono::{DateTime, Duration, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use serde_json::json;
use utoipa::ToSchema;

use crate::cart::{CartRef, CartView};
use crate::link_access::{self, Scope};
use crate::storefront::{self, Context, PlatformLink, PublicUrls, locale_path};
use crate::{audit, capability, cart, checkout_access, themes};

pub const MCP_PATH: &str = "/_p/mcp";
pub const CART_LINK_MINUTES: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AssistantAddress {
    pub market: String,
    pub locale: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AssistantAccess {
    pub enabled: bool,
    /// Whether the shop has a live theme; until then the addresses answer 404.
    pub published: bool,
    /// One address per market with a working domain and per language of that market.
    pub addresses: Vec<AssistantAddress>,
}

pub async fn access(tx: &mut TenantTx, urls: &PublicUrls) -> Result<AssistantAccess, Error> {
    let tenant_id = tx.tenant_id();
    let enabled = sqlx::query_scalar!(
        r#"SELECT settings -> 'assistant_access' IS DISTINCT FROM 'false'::jsonb AS "enabled!"
           FROM platform.tenants WHERE id = $1"#,
        tenant_id
    )
    .fetch_one(&mut **tx)
    .await?;
    let published = themes::active(tx).await?.artifact_id.is_some();
    let markets = storefront::markets(tx, urls).await?;
    let addresses = markets
        .iter()
        .filter_map(|m| m.base_url.as_ref().map(|base| (m, base)))
        .flat_map(|(m, base)| {
            m.locales_default_first()
                .map(move |locale| AssistantAddress {
                    market: m.name.clone(),
                    locale: locale.to_owned(),
                    url: format!("{base}{}", locale_path(&m.default_locale, locale, MCP_PATH)),
                })
        })
        .collect();
    Ok(AssistantAccess {
        enabled,
        published,
        addresses,
    })
}

pub async fn set_enabled(tx: &mut TenantTx, actor: &str, enabled: bool) -> Result<(), Error> {
    let tenant_id = tx.tenant_id();
    sqlx::query!(
        "UPDATE platform.tenants
         SET settings = settings || jsonb_build_object('assistant_access', $2::boolean)
         WHERE id = $1",
        tenant_id,
        enabled
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "assistant_access.updated",
        "assistant_access",
        None,
        &json!({ "enabled": enabled }),
    )
    .await?;
    Ok(())
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CartLink {
    /// Opens the cart in the shop's checkout, once.
    pub url: String,
    pub expires_at: DateTime<Utc>,
}

pub async fn cart_link(tx: &mut TenantTx, ctx: &Context, token: &str) -> Result<CartLink, Error> {
    let source = cart::find(tx, ctx, token).await?;
    checkout_access::require_lines(tx, source.id).await?;
    let (copy, _) = cart::create(tx, ctx).await?;
    cart::copy_lines_and_coupons(tx, source.id, copy).await?;
    let minted = capability::mint();
    let expires_at = ctx.now + Duration::minutes(CART_LINK_MINUTES);
    sqlx::query!(
        "INSERT INTO flow_restore_tokens
             (tenant_id, token_hash, cart_id, expires_at, from_assistant)
         VALUES ($1, $2, $3, $4, true)",
        tx.tenant_id(),
        minted.hash,
        copy,
        expires_at
    )
    .execute(&mut **tx)
    .await?;
    let links = storefront::links(tx, ctx).await?;
    Ok(CartLink {
        url: links.href(PlatformLink::RestoreCart(&minted.token)),
        expires_at,
    })
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AssistantCart {
    /// `None` once the link was used or has expired.
    pub cart: Option<CartView>,
}

/// The cart behind an assistant's link, without using the link. A reminder's link is `404`.
pub async fn linked_cart(
    tx: &mut TenantTx,
    ctx: &Context,
    token: &str,
) -> Result<AssistantCart, Error> {
    if !capability::well_formed(token) {
        return Err(Error::NotFound);
    }
    cart_by_link(tx, ctx, &capability::hash(token)).await
}

pub async fn linked_cart_by_grant(
    tx: &mut TenantTx,
    ctx: &Context,
    grant: &str,
) -> Result<AssistantCart, Error> {
    let link = link_access::read_link(tx, ctx, grant, Scope::RestoreCart).await?;
    cart_by_link(tx, ctx, &link).await
}

async fn cart_by_link(
    tx: &mut TenantTx,
    ctx: &Context,
    link: &[u8],
) -> Result<AssistantCart, Error> {
    let found = sqlx::query!(
        r#"SELECT c.id, c.market_id,
                  (t.used_at IS NULL AND t.expires_at > $3 AND c.status = 'open') AS "usable!"
           FROM flow_restore_tokens t JOIN carts c ON c.id = t.cart_id
           WHERE t.token_hash = $1 AND t.from_assistant AND c.market_id = $2"#,
        link,
        ctx.market.id,
        ctx.now
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    let cart = CartRef {
        id: found.id,
        market_id: found.market_id,
    };
    Ok(AssistantCart {
        cart: if found.usable {
            Some(cart::view(tx, ctx, &cart).await?)
        } else {
            None
        },
    })
}
