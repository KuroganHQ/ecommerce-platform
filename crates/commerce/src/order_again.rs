//! Order again (SHOP-278): the account origin mints a short-lived, single-use link for one of
//! the customer's orders; the shop reads it (by a link grant on a same-origin shop, by the link
//! itself on an isolated one) and fills its own cart. The link names the order and the market,
//! never the customer.

use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::cart::{self, CartRef, MAX_LINE_QUANTITY, MAX_LINES, NewLine};
use crate::checkout_access::{self, enter, require};
use crate::link_access::{self, Scope};
use crate::storefront::{self, Context, PlatformLink};
use crate::tenancy::CheckoutMode;
use crate::{capability, orders};

const LINK_MINUTES: i32 = 30;

#[derive(Debug, Clone, Copy)]
pub enum Credential<'a> {
    Grant(&'a str),
    Link(&'a str),
}

/// Why fewer pieces than ordered go into the cart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LeftOut {
    NotSold,
    OutOfStock,
    LimitedStock,
    CartFull,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrderAgainLine {
    /// Name and options as they were ordered.
    pub name: String,
    pub options_label: String,
    pub ordered: i32,
    /// How many pieces go into the cart now.
    pub added: i32,
    pub reason: Option<LeftOut>,
    /// Pieces in stock, with `limited_stock` only.
    pub available: Option<i32>,
    /// Pieces the cart already holds.
    pub in_cart: i32,
    #[serde(skip)]
    variant_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrderAgainView {
    pub number: String,
    pub lines: Vec<OrderAgainLine>,
    /// Sent back when filling the cart: the outcome the shopper has read.
    pub seen: String,
}

/// The shop's link for `customer`'s own `order`; `404` for any other order.
pub async fn link(
    tx: &mut TenantTx,
    ctx: &Context,
    customer: Uuid,
    order: Uuid,
) -> Result<String, Error> {
    if orders::customer_of(tx, order).await? != Some(customer) {
        return Err(Error::NotFound);
    }
    sqlx::query!(
        "DELETE FROM flow_restore_tokens WHERE order_id = $1 AND expires_at < now()",
        order
    )
    .execute(&mut **tx)
    .await?;
    let minted = capability::mint();
    sqlx::query!(
        "INSERT INTO flow_restore_tokens (tenant_id, token_hash, order_id, market_id, expires_at)
         VALUES ($1, $2, $3, $4, now() + make_interval(mins => $5))",
        tx.tenant_id(),
        minted.hash,
        order,
        ctx.market.id,
        LINK_MINUTES
    )
    .execute(&mut **tx)
    .await?;
    Ok(storefront::links(tx, ctx)
        .await?
        .href(PlatformLink::OrderAgain(&minted.token)))
}

/// What filling the cart would do now. Changes neither the cart nor the link.
pub async fn preview(
    tx: &mut TenantTx,
    ctx: &Context,
    credential: Credential<'_>,
    cart: Option<&str>,
) -> Result<OrderAgainView, Error> {
    let cart = open_cart(tx, ctx, credential, cart).await?;
    let hash = match credential {
        Credential::Grant(grant) => {
            link_access::read_link(tx, ctx, grant, Scope::OrderAgain).await?
        }
        Credential::Link(token) => link_access::link(token)?,
    };
    let order = sqlx::query_scalar!(
        r#"SELECT order_id AS "order_id!" FROM flow_restore_tokens
           WHERE token_hash = $1 AND market_id = $2 AND used_at IS NULL AND expires_at > now()"#,
        hash,
        ctx.market.id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    plan(tx, ctx, order, cart.as_ref()).await
}

/// Consumes the link and adds the goods to the open cart behind `cart`, or to a new one;
/// returns the cart's capability. `409 goods_changed`, consuming nothing, when the outcome is
/// not the one in `seen`.
pub async fn fill(
    tx: &mut TenantTx,
    ctx: &Context,
    credential: Credential<'_>,
    cart: Option<&str>,
    seen: &str,
) -> Result<String, Error> {
    let open = open_cart(tx, ctx, credential, cart).await?;
    let hash = match credential {
        Credential::Grant(grant) => {
            link_access::complete_link(tx, ctx, grant, Scope::OrderAgain).await?
        }
        Credential::Link(token) => link_access::link(token)?,
    };
    let order = sqlx::query_scalar!(
        r#"UPDATE flow_restore_tokens SET used_at = now()
           WHERE token_hash = $1 AND market_id = $2 AND used_at IS NULL AND expires_at > now()
           RETURNING order_id AS "order_id!""#,
        hash,
        ctx.market.id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    let plan = plan(tx, ctx, order, open.as_ref()).await?;
    if plan.seen != seen || plan.lines.iter().all(|l| l.added == 0) {
        return Err(Error::Conflict {
            code: "goods_changed",
            detail: "the goods that can be added changed; read them again".into(),
        });
    }
    let (target, token) = match (open, cart) {
        (Some(open), Some(token)) => (open, token.to_owned()),
        _ => new_cart(tx, ctx, credential).await?,
    };
    for line in plan.lines {
        if let Some(variant_id) = line.variant_id.filter(|_| line.added > 0) {
            let line = NewLine {
                variant_id,
                quantity: line.added,
            };
            cart::add_line(tx, ctx, &target, &line).await?;
        }
    }
    Ok(token)
}

async fn open_cart(
    tx: &mut TenantTx,
    ctx: &Context,
    credential: Credential<'_>,
    token: Option<&str>,
) -> Result<Option<CartRef>, Error> {
    if let Credential::Link(_) = credential {
        require(&enter(tx, ctx).await?, CheckoutMode::Isolated)?;
    }
    let Some(token) = token else {
        return Ok(None);
    };
    let found = match credential {
        Credential::Grant(_) => cart::find(tx, ctx, token).await,
        Credential::Link(_) => checkout_access::open(tx, ctx, token).await,
    };
    match found {
        Ok(cart) => Ok(Some(cart)),
        Err(Error::NotFound) => Ok(None),
        Err(e) => Err(e),
    }
}

async fn new_cart(
    tx: &mut TenantTx,
    ctx: &Context,
    credential: Credential<'_>,
) -> Result<(CartRef, String), Error> {
    let (id, shop_token) = cart::create(tx, ctx).await?;
    let token = match credential {
        Credential::Grant(_) => shop_token,
        Credential::Link(_) => {
            let p = enter(tx, ctx).await?;
            checkout_access::bind(tx, id, &p)
                .await?
                .ok_or_else(|| Error::Internal("a new cart is not open".into()))?
        }
    };
    let cart = CartRef {
        id,
        market_id: ctx.market.id,
    };
    Ok((cart, token))
}

async fn plan(
    tx: &mut TenantTx,
    ctx: &Context,
    order: Uuid,
    cart: Option<&CartRef>,
) -> Result<OrderAgainView, Error> {
    let number = sqlx::query_scalar!("SELECT number FROM orders WHERE id = $1", order)
        .fetch_one(&mut **tx)
        .await?;
    let ordered = sqlx::query!(
        r#"SELECT variant_id, sum(quantity)::int AS "quantity!",
                  (array_agg(name ORDER BY position))[1] AS "name!",
                  (array_agg(options_label ORDER BY position))[1] AS "options_label!"
           FROM order_lines WHERE order_id = $1
           GROUP BY variant_id, CASE WHEN variant_id IS NULL THEN id END
           ORDER BY min(position)"#,
        order
    )
    .fetch_all(&mut **tx)
    .await?;
    let held = match cart {
        Some(cart) => cart::quantities(tx, cart.id).await?,
        None => Default::default(),
    };
    let mut free_lines = MAX_LINES - held.len() as i64;
    let mut seen = String::new();
    let mut lines = Vec::with_capacity(ordered.len());
    for l in ordered {
        let in_cart = l.variant_id.and_then(|v| held.get(&v)).copied();
        let mut line = OrderAgainLine {
            name: l.name,
            options_label: l.options_label,
            ordered: l.quantity,
            added: 0,
            reason: Some(LeftOut::NotSold),
            available: None,
            in_cart: in_cart.unwrap_or(0),
            variant_id: l.variant_id,
        };
        if let Some(variant) = l.variant_id
            && cart::for_sale(tx, ctx, variant).await?
        {
            let stock = cart::sellable(tx, variant).await?;
            let limit = stock.unwrap_or(MAX_LINE_QUANTITY).min(MAX_LINE_QUANTITY);
            line.added = l.quantity.min(limit - line.in_cart).max(0);
            line.reason = if in_cart.is_none() && line.added > 0 && free_lines == 0 {
                line.added = 0;
                Some(LeftOut::CartFull)
            } else if line.added == l.quantity {
                None
            } else if stock == Some(0) {
                Some(LeftOut::OutOfStock)
            } else if stock.is_some_and(|s| s <= MAX_LINE_QUANTITY) {
                line.available = stock;
                Some(LeftOut::LimitedStock)
            } else {
                Some(LeftOut::CartFull)
            };
            if in_cart.is_none() && line.added > 0 {
                free_lines -= 1;
            }
        }
        seen.push_str(&format!("{:?}:{};", line.variant_id, line.added));
        lines.push(line);
    }
    Ok(OrderAgainView {
        number: number.to_string(),
        lines,
        seen: hex::encode(capability::hash(&seen)),
    })
}
