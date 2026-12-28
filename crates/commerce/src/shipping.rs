//! Shipping methods (spec §7.4, §10.5): per market, a carrier kind, localized names and the
//! rate rules: a flat price, optional weight tiers (the first tier covering the cart's weight
//! wins; heavier carts cannot use the method), an optional free-over threshold on the goods
//! after the coupon, and cash on delivery with its fee.

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use platform::queue;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit;
use crate::carriers::CarrierKind;
use crate::catalog::{I18n, check_i18n};
use crate::dispatch::DispatchCalendar;
use crate::markets::invalid;
use crate::modules::{ModuleKind, accounts};
use crate::money::Currency;
use crate::storefront::MarketCtx;
use crate::storefront::product::DeliveryEstimate;
use crate::tax;

/// Upper bound for a fee (10^8 minor units).
const MAX_FEE: i64 = 100_000_000;
const MAX_TIERS: usize = 20;
const MAX_DELIVERY_DAYS: i16 = 60;

/// Outbox event after every change of what the market's checkout offers (purges the shop's pages).
pub const CHANGED_EVENT: &str = "shipping_method.changed";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Carrier {
    /// Packeta (Zásilkovna) pickup points and boxes, chosen in the Packeta widget.
    PacketaPickup,
    PacketaHome,
    Ppl,
    GlsAddress,
    InpostAddress,
    InpostPoint,
    DpdCzAddress,
    GlsPoint,
    DpdCzPoint,
    BalikovnaPoint,
    /// The customer collects the parcel at the merchant.
    PersonalPickup,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pickup {
    None,
    PacketaWidget,
    List(PointList),
}

/// Whose list of pickup points a service chooses from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointList {
    Gls,
    DpdCz,
    Inpost,
    Balikovna,
}

impl Carrier {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PacketaPickup => "packeta_pickup",
            Self::PacketaHome => "packeta_home",
            Self::Ppl => "ppl",
            Self::GlsAddress => "gls_address",
            Self::InpostAddress => "inpost_address",
            Self::InpostPoint => "inpost_point",
            Self::DpdCzAddress => "dpd_cz_address",
            Self::GlsPoint => "gls_point",
            Self::DpdCzPoint => "dpd_cz_point",
            Self::BalikovnaPoint => "balikovna_point",
            Self::PersonalPickup => "personal_pickup",
        }
    }

    pub fn parse(s: &str) -> Result<Self, Error> {
        Ok(match s {
            "packeta_pickup" => Self::PacketaPickup,
            "packeta_home" => Self::PacketaHome,
            "ppl" => Self::Ppl,
            "gls_address" => Self::GlsAddress,
            "inpost_address" => Self::InpostAddress,
            "inpost_point" => Self::InpostPoint,
            "dpd_cz_address" => Self::DpdCzAddress,
            "gls_point" => Self::GlsPoint,
            "dpd_cz_point" => Self::DpdCzPoint,
            "balikovna_point" => Self::BalikovnaPoint,
            "personal_pickup" => Self::PersonalPickup,
            other => return Err(Error::Internal(format!("unknown carrier {other}"))),
        })
    }

    pub fn pickup(self) -> Pickup {
        match self {
            Self::PacketaPickup => Pickup::PacketaWidget,
            Self::GlsPoint => Pickup::List(PointList::Gls),
            Self::DpdCzPoint => Pickup::List(PointList::DpdCz),
            Self::InpostPoint => Pickup::List(PointList::Inpost),
            Self::BalikovnaPoint => Pickup::List(PointList::Balikovna),
            Self::PacketaHome
            | Self::Ppl
            | Self::GlsAddress
            | Self::InpostAddress
            | Self::DpdCzAddress
            | Self::PersonalPickup => Pickup::None,
        }
    }

    pub fn point_list(self) -> Option<PointList> {
        match self.pickup() {
            Pickup::List(list) => Some(list),
            Pickup::None | Pickup::PacketaWidget => None,
        }
    }

    pub fn needs_pickup_point(self) -> bool {
        self.pickup() != Pickup::None
    }

    pub fn needs_phone(self) -> bool {
        match self {
            Self::GlsPoint | Self::InpostAddress | Self::InpostPoint => true,
            Self::PacketaPickup
            | Self::PacketaHome
            | Self::Ppl
            | Self::GlsAddress
            | Self::DpdCzAddress
            | Self::DpdCzPoint
            | Self::BalikovnaPoint
            | Self::PersonalPickup => false,
        }
    }

    fn takes_phone(self, phone: &str) -> bool {
        CarrierKind::of(self).is_none_or(|c| c.takes_phone(phone))
    }

    pub(crate) fn phone_to_call<const N: usize>(self, known: [&Option<String>; N]) -> Option<&str> {
        let known = || known.into_iter().flatten();
        let taken = known().find(|p| self.takes_phone(p));
        taken.or_else(|| known().next()).map(String::as_str)
    }

    pub(crate) fn phone_refusal(self, phone: Option<&str>) -> Option<(&'static str, &'static str)> {
        match phone {
            _ if !self.needs_phone() => None,
            None => Some((
                "phone_required",
                "the carrier needs a phone number for this delivery",
            )),
            Some(p) => (!self.takes_phone(p)).then_some((
                "phone_not_polish",
                "InPost delivers only with a Polish phone number",
            )),
        }
    }
}

/// The state system a shop records its own counter payments in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CounterRecording {
    Eet,
    Ekasa,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WeightTier {
    /// Carts up to this weight (grams, inclusive) pay `price_minor`.
    pub up_to_g: i64,
    pub price_minor: i64,
}

/// Working days from the order to the delivery, the shop's own packing time included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryDays {
    pub from: i16,
    pub to: i16,
}

impl DeliveryDays {
    fn stored(from: Option<i16>, to: Option<i16>) -> Option<Self> {
        Some(Self {
            from: from?,
            to: to?,
        })
    }

    fn valid(self) -> bool {
        0 <= self.from && self.from <= self.to && self.to <= MAX_DELIVERY_DAYS
    }

    /// From the fastest to the slowest of `methods`; `None` when any of them has no time set.
    pub(crate) fn across(methods: &[ShippingMethod]) -> Option<Self> {
        let days: Vec<Self> = methods
            .iter()
            .map(|m| m.delivery_days)
            .collect::<Option<_>>()?;
        Some(Self {
            from: days.iter().map(|d| d.from).min()?,
            to: days.iter().map(|d| d.to).max()?,
        })
    }

    pub fn ordered_at(self, at: DateTime<Utc>, calendar: &DispatchCalendar) -> DeliveryEstimate {
        let after = |days: i16| calendar.working_days_after_dispatch(at, days.unsigned_abs());
        DeliveryEstimate {
            from: after(self.from),
            to: after(self.to),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ShippingMethod {
    pub id: Uuid,
    pub market_id: Uuid,
    pub carrier: Carrier,
    pub name_i18n: I18n,
    pub description_i18n: I18n,
    /// Flat price (gross, market currency) when there are no weight tiers.
    pub price_minor: i64,
    /// Free when the goods after the coupon reach this amount.
    pub free_over_minor: Option<i64>,
    /// Ascending by weight; empty = flat price.
    pub weight_tiers: Vec<WeightTier>,
    pub cod_allowed: bool,
    /// Cash-on-delivery fee (gross), charged as the payment fee.
    pub cod_fee_minor: i64,
    pub active: bool,
    pub position: i32,
    /// `null` promises no delivery date, in checkout nor on the shop's pages.
    pub delivery_days: Option<DeliveryDays>,
    /// When staff confirmed that the shop records its counter payments itself.
    pub counter_recording_confirmed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl ShippingMethod {
    pub(crate) fn carrier_is_on(&self, on: &[ModuleKind]) -> bool {
        CarrierKind::of(self.carrier).is_none_or(|c| on.contains(&c.into()))
    }

    pub(crate) fn is_offered(
        &self,
        on: &[ModuleKind],
        currency: Currency,
        country: Option<&str>,
    ) -> bool {
        self.active
            && self.carrier_is_on(on)
            && CarrierKind::of(self.carrier)
                .is_none_or(|c| c.sells_in(currency) && country.is_none_or(|to| c.delivers_to(to)))
    }

    pub(crate) fn with_cash_of_contracts(mut self, without: &[ModuleKind]) -> Self {
        self.cod_allowed &=
            CarrierKind::of(self.carrier).is_none_or(|c| !without.contains(&c.into()));
        self
    }

    pub(crate) fn with_cash_in(mut self, currency: Currency, country: Option<&str>) -> Self {
        self.cod_allowed &= country.is_none_or(|to| {
            CarrierKind::of(self.carrier)
                .is_none_or(|carrier| carrier.collects(to, currency.code()))
        });
        self
    }

    /// The shipping price for goods worth `goods_minor` (after the coupon) weighing
    /// `weight_g`; `None` when the cart is too heavy for every tier.
    pub fn quote(&self, goods_minor: i64, weight_g: i64) -> Option<i64> {
        let price = if self.weight_tiers.is_empty() {
            self.price_minor
        } else {
            self.weight_tiers
                .iter()
                .find(|t| weight_g <= t.up_to_g)?
                .price_minor
        };
        Some(match self.free_over_minor {
            Some(threshold) if goods_minor >= threshold => 0,
            _ => price,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct ShippingMethodInput {
    pub market_id: Uuid,
    pub carrier: Carrier,
    #[schema(example = json!({"cs": "Zásilkovna – výdejní místo"}))]
    pub name_i18n: I18n,
    #[serde(default)]
    pub description_i18n: I18n,
    pub price_minor: i64,
    #[serde(default)]
    pub free_over_minor: Option<i64>,
    #[serde(default)]
    pub weight_tiers: Vec<WeightTier>,
    #[serde(default)]
    pub cod_allowed: bool,
    #[serde(default)]
    pub cod_fee_minor: i64,
    #[serde(default = "yes")]
    pub active: bool,
    #[serde(default)]
    pub position: i32,
    /// 0-60 days; `null` promises no delivery date, in checkout nor on the shop's pages.
    #[serde(default)]
    pub delivery_days: Option<DeliveryDays>,
    /// Staff confirm that the shop records its counter payments itself. Required to turn on cash
    /// on delivery at personal pickup when the list names a `counter_recording`; the confirmation
    /// then holds until that payment is turned off.
    #[serde(default)]
    pub counter_recording_confirmed: bool,
}

fn yes() -> bool {
    true
}

fn takes_counter_payment(carrier: Carrier, cod_allowed: bool, active: bool) -> bool {
    carrier == Carrier::PersonalPickup && cod_allowed && active
}

impl ShippingMethodInput {
    fn takes_counter_payment(&self) -> bool {
        takes_counter_payment(self.carrier, self.cod_allowed, self.active)
    }

    pub fn validate(&self) -> Result<(), Error> {
        const CODE: &str = "invalid_shipping_method";
        check_i18n("name_i18n", CODE, &self.name_i18n, 100, true)?;
        check_i18n("description_i18n", CODE, &self.description_i18n, 300, false)?;
        let fee = |v: i64| (0..=MAX_FEE).contains(&v);
        if !fee(self.price_minor) || !fee(self.cod_fee_minor) {
            return Err(invalid(CODE, format!("prices must be 0-{MAX_FEE}")));
        }
        if self
            .free_over_minor
            .is_some_and(|f| !(1..=MAX_FEE * 1000).contains(&f))
        {
            return Err(invalid(CODE, "free_over_minor must be positive"));
        }
        if self.weight_tiers.len() > MAX_TIERS {
            return Err(invalid(CODE, format!("at most {MAX_TIERS} weight tiers")));
        }
        let mut last = 0;
        for t in &self.weight_tiers {
            if t.up_to_g <= last || t.up_to_g > 1_000_000_000 || !fee(t.price_minor) {
                return Err(invalid(
                    CODE,
                    "weight tiers must ascend by up_to_g (grams) with valid prices",
                ));
            }
            last = t.up_to_g;
        }
        if !self.cod_allowed && self.cod_fee_minor != 0 {
            return Err(invalid(CODE, "a COD fee needs cod_allowed"));
        }
        if self.delivery_days.is_some_and(|d| !d.valid()) {
            return Err(invalid(
                CODE,
                format!("delivery_days must be 0-{MAX_DELIVERY_DAYS} with from <= to"),
            ));
        }
        if !(0..=10_000).contains(&self.position) {
            return Err(invalid(CODE, "position must be 0-10000"));
        }
        Ok(())
    }
}

struct Row {
    id: Uuid,
    market_id: Uuid,
    carrier: String,
    name_i18n: serde_json::Value,
    description_i18n: serde_json::Value,
    price_minor: i64,
    free_over_minor: Option<i64>,
    weight_tiers: serde_json::Value,
    cod_allowed: bool,
    cod_fee_minor: i64,
    active: bool,
    position: i32,
    delivery_days_from: Option<i16>,
    delivery_days_to: Option<i16>,
    counter_recording_confirmed_at: Option<DateTime<Utc>>,
    created_at: DateTime<Utc>,
    updated_at: DateTime<Utc>,
}

impl Row {
    fn into_method(self) -> Result<ShippingMethod, Error> {
        let bad = |e: serde_json::Error| Error::Internal(format!("stored shipping method: {e}"));
        Ok(ShippingMethod {
            id: self.id,
            market_id: self.market_id,
            carrier: Carrier::parse(&self.carrier)?,
            name_i18n: serde_json::from_value(self.name_i18n).map_err(bad)?,
            description_i18n: serde_json::from_value(self.description_i18n).map_err(bad)?,
            price_minor: self.price_minor,
            free_over_minor: self.free_over_minor,
            weight_tiers: serde_json::from_value(self.weight_tiers).map_err(bad)?,
            cod_allowed: self.cod_allowed,
            cod_fee_minor: self.cod_fee_minor,
            active: self.active,
            position: self.position,
            delivery_days: DeliveryDays::stored(self.delivery_days_from, self.delivery_days_to),
            counter_recording_confirmed_at: self.counter_recording_confirmed_at,
            created_at: self.created_at,
            updated_at: self.updated_at,
        })
    }
}

fn to_json<T: Serialize>(v: &T) -> Result<serde_json::Value, Error> {
    serde_json::to_value(v).map_err(|e| Error::Internal(e.to_string()))
}

/// Every method of the tenant (or of one market), by market and position.
pub async fn list(
    tx: &mut TenantTx,
    market_id: Option<Uuid>,
) -> Result<Vec<ShippingMethod>, Error> {
    sqlx::query_as!(
        Row,
        "SELECT id, market_id, carrier, name_i18n, description_i18n, price_minor, free_over_minor,
                weight_tiers, cod_allowed, cod_fee_minor, active, position,
                delivery_days_from, delivery_days_to,
                counter_recording_confirmed_at, created_at, updated_at
         FROM shipping_methods
         WHERE $1::uuid IS NULL OR market_id = $1
         ORDER BY market_id, position, created_at",
        market_id
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .filter(|r| {
        let known = Carrier::parse(&r.carrier).is_ok();
        if !known {
            tracing::warn!(
                carrier = r.carrier,
                "stored shipping method is not known to this version"
            );
        }
        known
    })
    .map(Row::into_method)
    .collect()
}

pub async fn get(tx: &mut TenantTx, id: Uuid) -> Result<ShippingMethod, Error> {
    sqlx::query_as!(
        Row,
        "SELECT id, market_id, carrier, name_i18n, description_i18n, price_minor, free_over_minor,
                weight_tiers, cod_allowed, cod_fee_minor, active, position,
                delivery_days_from, delivery_days_to,
                counter_recording_confirmed_at, created_at, updated_at
         FROM shipping_methods WHERE id = $1",
        id
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?
    .into_method()
}

pub async fn offered(
    tx: &mut TenantTx,
    market: &MarketCtx,
    country: Option<&str>,
) -> Result<Vec<ShippingMethod>, Error> {
    let on = accounts::enabled(tx).await?;
    let without_cash = accounts::without_cash(tx).await?;
    Ok(list(tx, Some(market.id))
        .await?
        .into_iter()
        .filter(|m| m.is_offered(&on, market.currency, country))
        .map(|m| m.with_cash_of_contracts(&without_cash))
        .collect())
}

/// The lowest free-shipping threshold among the methods the market offers (the theme's
/// free-delivery progress bar).
pub async fn lowest_free_threshold(
    tx: &mut TenantTx,
    market: &MarketCtx,
) -> Result<Option<i64>, Error> {
    Ok(offered(tx, market, None)
        .await?
        .iter()
        .filter_map(|m| m.free_over_minor)
        .min())
}

pub async fn counter_recording(tx: &mut TenantTx) -> Result<Option<CounterRecording>, Error> {
    let profile = tax::get(tx).await?;
    Ok(
        match profile.as_ref().map(|p| p.establishment_country.as_str()) {
            Some("CZ") => Some(CounterRecording::Eet),
            Some("SK") => Some(CounterRecording::Ekasa),
            _ => None,
        },
    )
}

async fn confirms_recording(
    tx: &mut TenantTx,
    before: Option<&ShippingMethod>,
    input: &ShippingMethodInput,
) -> Result<bool, Error> {
    if !input.takes_counter_payment()
        || before.is_some_and(|m| m.counter_recording_confirmed_at.is_some())
        || counter_recording(tx).await?.is_none()
    {
        return Ok(false);
    }
    let was_on = before.is_some_and(|m| takes_counter_payment(m.carrier, m.cod_allowed, m.active));
    if !was_on && !input.counter_recording_confirmed {
        return Err(invalid(
            "counter_recording_unconfirmed",
            "confirm that the shop records payments at its own counter itself",
        ));
    }
    Ok(input.counter_recording_confirmed)
}

async fn record_confirmation(
    tx: &mut TenantTx,
    actor: &str,
    id: Uuid,
    input: &ShippingMethodInput,
) -> Result<(), Error> {
    audit::record(
        tx,
        actor,
        "shipping_method.counter_recording_confirmed",
        "shipping_method",
        Some(&id.to_string()),
        &json!({ "name_i18n": input.name_i18n }),
    )
    .await?;
    Ok(())
}

pub(crate) async fn changed(tx: &mut TenantTx) -> Result<(), Error> {
    queue::publish(&mut **tx, CHANGED_EVENT, &json!({})).await?;
    Ok(())
}

async fn market_exists(tx: &mut TenantTx, market_id: Uuid) -> Result<(), Error> {
    sqlx::query_scalar!("SELECT id FROM markets WHERE id = $1", market_id)
        .fetch_optional(&mut **tx)
        .await?
        .map(|_| ())
        .ok_or_else(|| invalid("unknown_market", "no such market"))
}

pub async fn create(
    tx: &mut TenantTx,
    actor: &str,
    input: &ShippingMethodInput,
) -> Result<ShippingMethod, Error> {
    input.validate()?;
    market_exists(tx, input.market_id).await?;
    let confirms = confirms_recording(tx, None, input).await?;
    let id = sqlx::query_scalar!(
        "INSERT INTO shipping_methods (id, tenant_id, market_id, carrier, name_i18n, description_i18n,
             price_minor, free_over_minor, weight_tiers, cod_allowed, cod_fee_minor, active, position,
             counter_recording_confirmed_at, counter_recording_confirmed_by,
             delivery_days_from, delivery_days_to)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13,
             CASE WHEN $14 THEN now() END, CASE WHEN $14 THEN $15 END, $16, $17) RETURNING id",
        crate::id::new_id(),
        tx.tenant_id(),
        input.market_id,
        input.carrier.as_str(),
        to_json(&input.name_i18n)?,
        to_json(&input.description_i18n)?,
        input.price_minor,
        input.free_over_minor,
        to_json(&input.weight_tiers)?,
        input.cod_allowed,
        input.cod_fee_minor,
        input.active,
        input.position,
        confirms,
        actor,
        input.delivery_days.map(|d| d.from),
        input.delivery_days.map(|d| d.to)
    )
    .fetch_one(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "shipping_method.created",
        "shipping_method",
        Some(&id.to_string()),
        &to_json(input)?,
    )
    .await?;
    if confirms {
        record_confirmation(tx, actor, id, input).await?;
    }
    changed(tx).await?;
    get(tx, id).await
}

/// Replaces a method. Its market cannot change (orders and carts point at it).
pub async fn update(
    tx: &mut TenantTx,
    actor: &str,
    id: Uuid,
    input: &ShippingMethodInput,
) -> Result<ShippingMethod, Error> {
    input.validate()?;
    sqlx::query_scalar!(
        "SELECT id FROM shipping_methods WHERE id = $1 FOR UPDATE",
        id
    )
    .fetch_optional(&mut **tx)
    .await?;
    let before = get(tx, id).await?;
    if before.market_id != input.market_id {
        return Err(invalid(
            "invalid_shipping_method",
            "a method cannot move to another market",
        ));
    }
    let confirms = confirms_recording(tx, Some(&before), input).await?;
    sqlx::query!(
        "UPDATE shipping_methods SET carrier = $2, name_i18n = $3, description_i18n = $4,
             price_minor = $5, free_over_minor = $6, weight_tiers = $7, cod_allowed = $8,
             cod_fee_minor = $9, active = $10, position = $11, updated_at = now(),
             counter_recording_confirmed_at = CASE WHEN $12 THEN now()
                 WHEN $13 THEN counter_recording_confirmed_at END,
             counter_recording_confirmed_by = CASE WHEN $12 THEN $14
                 WHEN $13 THEN counter_recording_confirmed_by END,
             delivery_days_from = $15, delivery_days_to = $16
         WHERE id = $1",
        id,
        input.carrier.as_str(),
        to_json(&input.name_i18n)?,
        to_json(&input.description_i18n)?,
        input.price_minor,
        input.free_over_minor,
        to_json(&input.weight_tiers)?,
        input.cod_allowed,
        input.cod_fee_minor,
        input.active,
        input.position,
        confirms,
        input.takes_counter_payment(),
        actor,
        input.delivery_days.map(|d| d.from),
        input.delivery_days.map(|d| d.to)
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "shipping_method.updated",
        "shipping_method",
        Some(&id.to_string()),
        &json!({ "before": before, "after": input }),
    )
    .await?;
    if confirms {
        record_confirmation(tx, actor, id, input).await?;
    }
    changed(tx).await?;
    get(tx, id).await
}

/// Deletes a method; carts that had it selected lose the selection, orders keep their snapshot.
pub async fn delete(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<(), Error> {
    let before = get(tx, id).await?;
    sqlx::query!("DELETE FROM shipping_methods WHERE id = $1", id)
        .execute(&mut **tx)
        .await?;
    audit::record(
        tx,
        actor,
        "shipping_method.deleted",
        "shipping_method",
        Some(&id.to_string()),
        &to_json(&before)?,
    )
    .await?;
    changed(tx).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn method(tiers: Vec<WeightTier>, free: Option<i64>) -> ShippingMethod {
        ShippingMethod {
            id: Uuid::nil(),
            market_id: Uuid::nil(),
            carrier: Carrier::Ppl,
            name_i18n: I18n::new(),
            description_i18n: I18n::new(),
            price_minor: 9900,
            free_over_minor: free,
            weight_tiers: tiers,
            cod_allowed: false,
            cod_fee_minor: 0,
            active: true,
            position: 0,
            delivery_days: None,
            counter_recording_confirmed_at: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn flat_tiers_and_free_over() {
        let flat = method(vec![], Some(150_000));
        assert_eq!(flat.quote(149_999, 99_999), Some(9900));
        assert_eq!(flat.quote(150_000, 99_999), Some(0));

        let tiers = vec![
            WeightTier {
                up_to_g: 2000,
                price_minor: 7900,
            },
            WeightTier {
                up_to_g: 10_000,
                price_minor: 12_900,
            },
        ];
        let tiered = method(tiers, None);
        assert_eq!(tiered.quote(1, 0), Some(7900));
        assert_eq!(tiered.quote(1, 2000), Some(7900));
        assert_eq!(tiered.quote(1, 2001), Some(12_900));
        assert_eq!(tiered.quote(1, 10_001), None, "too heavy");
    }

    fn input() -> ShippingMethodInput {
        ShippingMethodInput {
            market_id: Uuid::nil(),
            carrier: Carrier::PacketaPickup,
            name_i18n: I18n::from([("cs".into(), "Zásilkovna".into())]),
            description_i18n: I18n::new(),
            price_minor: 7900,
            free_over_minor: Some(150_000),
            weight_tiers: vec![],
            cod_allowed: true,
            cod_fee_minor: 3900,
            active: true,
            position: 0,
            delivery_days: None,
            counter_recording_confirmed: false,
        }
    }

    #[test]
    fn delivery_is_counted_in_working_days_of_the_shop() {
        let expected = |ordered: &str, from, to| {
            let at = ordered.parse().unwrap();
            let d = DeliveryDays { from, to }.ordered_at(at, &DispatchCalendar::default());
            (d.from.to_string(), d.to.to_string())
        };
        let days = |a: &str, b: &str| (a.to_owned(), b.to_owned());
        assert_eq!(
            expected("2027-01-04T09:00:00Z", 1, 3),
            days("2027-01-05", "2027-01-07")
        );
        assert_eq!(
            expected("2027-01-07T09:00:00Z", 1, 3),
            days("2027-01-08", "2027-01-12"),
            "over a weekend"
        );
        assert_eq!(
            expected("2027-01-01T22:30:00Z", 1, 3),
            days("2027-01-04", "2027-01-06"),
            "Friday night in the shop"
        );
        assert_eq!(
            expected("2027-01-01T23:30:00Z", 1, 3),
            days("2027-01-05", "2027-01-07"),
            "already Saturday in the shop: counted from Monday"
        );
        assert_eq!(
            expected("2027-01-04T09:00:00Z", 0, 0),
            days("2027-01-04", "2027-01-04")
        );
    }

    #[test]
    fn validation() {
        assert!(input().validate().is_ok());
        let bad = [
            ShippingMethodInput {
                name_i18n: I18n::new(),
                ..input()
            },
            ShippingMethodInput {
                price_minor: -1,
                ..input()
            },
            ShippingMethodInput {
                free_over_minor: Some(0),
                ..input()
            },
            ShippingMethodInput {
                cod_allowed: false,
                ..input()
            },
            ShippingMethodInput {
                delivery_days: Some(DeliveryDays { from: 3, to: 2 }),
                ..input()
            },
            ShippingMethodInput {
                delivery_days: Some(DeliveryDays { from: 1, to: 61 }),
                ..input()
            },
            ShippingMethodInput {
                weight_tiers: vec![
                    WeightTier {
                        up_to_g: 5000,
                        price_minor: 1,
                    },
                    WeightTier {
                        up_to_g: 5000,
                        price_minor: 2,
                    },
                ],
                ..input()
            },
        ];
        for b in bad {
            assert!(b.validate().is_err(), "{b:?}");
        }
    }
}
