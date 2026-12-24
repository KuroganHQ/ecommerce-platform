use platform::Error;
use platform::db::TenantTx;
use uuid::Uuid;

use crate::checkout_access::{enter, placed_by};
use crate::link_access::{self, Scope};
use crate::storefront::Context;
use crate::tenancy::CheckoutMode;
use crate::{capability, orders};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Pay,
    /// Pays with nothing but the emailed link.
    PayByLink,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Credentials<'a> {
    pub checkout: Option<&'a str>,
    pub grant: Option<&'a str>,
}

pub async fn authorize(
    tx: &mut TenantTx,
    ctx: &Context,
    order: Uuid,
    credentials: Credentials<'_>,
) -> Result<Access, Error> {
    if let Some(checkout) = credentials.checkout
        && pays(tx, ctx, order, checkout).await?
    {
        return Ok(Access::Pay);
    }
    let grant = credentials.grant.ok_or(Error::NotFound)?;
    link_access::authorize(tx, ctx, grant, Scope::OrderRead(order)).await?;
    let link = sqlx::query_scalar!(
        "SELECT link_hash FROM link_grants WHERE token_hash = $1",
        capability::hash(grant)
    )
    .fetch_one(&mut **tx)
    .await?;
    by_link(tx, order, link.as_deref().unwrap_or_default()).await
}

/// What the emailed order link `token` allows by itself.
pub async fn link(tx: &mut TenantTx, order: Uuid, token: &str) -> Result<Access, Error> {
    by_link(tx, order, &capability::hash(token)).await
}

async fn by_link(tx: &mut TenantTx, order: Uuid, link_hash: &[u8]) -> Result<Access, Error> {
    Ok(if orders::link_pays(tx, order, link_hash).await? {
        Access::PayByLink
    } else {
        Access::Read
    })
}

pub async fn may_pay(
    tx: &mut TenantTx,
    ctx: &Context,
    order: Uuid,
    checkout: Option<&str>,
    customer: Option<Uuid>,
) -> Result<bool, Error> {
    if let Some(checkout) = checkout
        && ctx.origin.is_some()
        && pays(tx, ctx, order, checkout).await?
    {
        return Ok(true);
    }
    Ok(customer.is_some()
        && !same_origin(tx, ctx).await?
        && orders::customer_of(tx, order).await? == customer)
}

pub async fn page(
    tx: &mut TenantTx,
    ctx: &Context,
    order: Uuid,
    token: &str,
) -> Result<String, Error> {
    Ok(if same_origin(tx, ctx).await? {
        format!("/o/{order}")
    } else {
        format!("/o/{token}")
    })
}

async fn same_origin(tx: &mut TenantTx, ctx: &Context) -> Result<bool, Error> {
    Ok(ctx.origin.is_some() && enter(tx, ctx).await?.mode == CheckoutMode::SameOrigin)
}

async fn pays(
    tx: &mut TenantTx,
    ctx: &Context,
    order: Uuid,
    checkout: &str,
) -> Result<bool, Error> {
    let cart = match placed_by(tx, ctx, checkout).await {
        Ok(cart) => cart,
        Err(Error::NotFound) => return Ok(false),
        Err(e) => return Err(e),
    };
    Ok(sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM orders WHERE id = $1 AND cart_id = $2) AS "placed!""#,
        order,
        cart.id
    )
    .fetch_one(&mut **tx)
    .await?)
}
