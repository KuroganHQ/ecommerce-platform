//! Markets (spec §5.1): a country group with currency and locales, owned by one tenant.

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::money::Currency;
use crate::plans::{self, Limit};
use crate::{audit, pricing, unique_violation};

/// What a new shop starts with in the country of its business.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub struct HomeMarket {
    /// ISO 3166-1 alpha-2.
    pub country: &'static str,
    /// The market's name, as the country calls itself.
    pub name: &'static str,
    pub currency: Currency,
    /// The language of the shop's texts: the country's own where we have templates in it.
    pub locale: &'static str,
}

impl HomeMarket {
    const fn new(
        country: &'static str,
        name: &'static str,
        currency: Currency,
        locale: &'static str,
    ) -> Self {
        Self {
            country,
            name,
            currency,
            locale,
        }
    }

    pub fn of(country: &str) -> Option<&'static Self> {
        HOME_MARKETS.iter().find(|m| m.country == country)
    }
}

pub const CZECHIA: HomeMarket = HomeMarket::new("CZ", "Česko", Currency::Czk, "cs");

pub const HOME_MARKETS: [HomeMarket; 27] = [
    HomeMarket::new("AT", "Österreich", Currency::Eur, "en"),
    HomeMarket::new("BE", "Belgique / België", Currency::Eur, "en"),
    HomeMarket::new("BG", "България", Currency::Eur, "en"),
    HomeMarket::new("CY", "Κύπρος", Currency::Eur, "en"),
    CZECHIA,
    HomeMarket::new("DE", "Deutschland", Currency::Eur, "en"),
    HomeMarket::new("DK", "Danmark", Currency::Dkk, "en"),
    HomeMarket::new("EE", "Eesti", Currency::Eur, "en"),
    HomeMarket::new("ES", "España", Currency::Eur, "en"),
    HomeMarket::new("FI", "Suomi", Currency::Eur, "en"),
    HomeMarket::new("FR", "France", Currency::Eur, "en"),
    HomeMarket::new("GR", "Ελλάδα", Currency::Eur, "en"),
    HomeMarket::new("HR", "Hrvatska", Currency::Eur, "en"),
    HomeMarket::new("HU", "Magyarország", Currency::Huf, "en"),
    HomeMarket::new("IE", "Ireland", Currency::Eur, "en"),
    HomeMarket::new("IT", "Italia", Currency::Eur, "en"),
    HomeMarket::new("LT", "Lietuva", Currency::Eur, "en"),
    HomeMarket::new("LU", "Luxembourg", Currency::Eur, "en"),
    HomeMarket::new("LV", "Latvija", Currency::Eur, "en"),
    HomeMarket::new("MT", "Malta", Currency::Eur, "en"),
    HomeMarket::new("NL", "Nederland", Currency::Eur, "en"),
    HomeMarket::new("PL", "Polska", Currency::Pln, "en"),
    HomeMarket::new("PT", "Portugal", Currency::Eur, "en"),
    HomeMarket::new("RO", "România", Currency::Ron, "en"),
    HomeMarket::new("SE", "Sverige", Currency::Sek, "en"),
    HomeMarket::new("SI", "Slovenija", Currency::Eur, "en"),
    HomeMarket::new("SK", "Slovensko", Currency::Eur, "sk"),
];

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Market {
    pub id: Uuid,
    pub code: String,
    pub name: String,
    pub country_codes: Vec<String>,
    pub currency: String,
    pub default_locale: String,
    pub locales: Vec<String>,
    pub tax_mode: TaxMode,
    pub is_default: bool,
    pub returns: ReturnsOffer,
    /// The market has an order in any state, so its currency and countries are fixed.
    pub has_orders: bool,
    pub created_at: DateTime<Utc>,
}

/// What the shop offers for returned goods beyond the law, as its website says it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
#[schema(as = MarketReturns)]
pub struct ReturnsOffer {
    /// Days from receiving the goods, 14-365. Null: the website states only the 14 days the law
    /// gives.
    #[schema(minimum = 14, maximum = 365)]
    pub days: Option<i16>,
    /// The shop pays for sending the goods back; only together with `days`.
    pub free: bool,
}

impl ReturnsOffer {
    fn validate(self) -> Result<(), Error> {
        const CODE: &str = "invalid_returns";
        match self.days {
            Some(days) if !(14..=365).contains(&days) => {
                Err(invalid(CODE, "days must be 14-365").in_field("returns.days"))
            }
            None if self.free => {
                Err(invalid(CODE, "a free return needs days").in_field("returns.days"))
            }
            _ => Ok(()),
        }
    }
}

/// Whether prices are entered gross (B2C, default) or net.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaxMode {
    #[default]
    Gross,
    Net,
}

impl TaxMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Gross => "gross",
            Self::Net => "net",
        }
    }

    fn parse(s: &str) -> Self {
        if s == "net" { Self::Net } else { Self::Gross }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewMarket {
    /// Lowercase identifier, unique per tenant, e.g. `sk`.
    #[schema(example = "sk")]
    pub code: String,
    #[schema(example = "Slovensko")]
    pub name: String,
    /// ISO 3166-1 alpha-2 ship-to countries.
    #[schema(example = json!(["SK"]))]
    pub country_codes: Vec<String>,
    /// ISO 4217 code.
    #[schema(example = "EUR")]
    pub currency: String,
    #[schema(example = "sk")]
    pub default_locale: String,
    #[schema(example = json!(["sk", "en"]))]
    pub locales: Vec<String>,
    #[serde(default)]
    pub tax_mode: TaxMode,
    /// Makes this the tenant's default market (the previous default loses the flag).
    #[serde(default)]
    pub is_default: bool,
}

/// The fields to change; an absent field keeps its value.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MarketUpdate {
    pub name: Option<String>,
    /// `409 market_has_orders` once the market has an order.
    pub country_codes: Option<Vec<String>>,
    /// `409 market_has_orders` once the market has an order; `409 market_has_amounts` while
    /// amounts in the old currency are left, `409 market_has_watches` while a shopper waits
    /// for a price in it.
    pub currency: Option<String>,
    pub default_locale: Option<String>,
    /// Texts of a language that is left out stay stored.
    pub locales: Option<Vec<String>>,
    pub returns: Option<ReturnsOffer>,
}

pub(crate) fn invalid(code: &'static str, detail: impl Into<String>) -> Error {
    Error::Validation {
        code,
        detail: detail.into(),
    }
}

pub(crate) fn all_bytes(
    s: &str,
    len: std::ops::RangeInclusive<usize>,
    ok: impl Fn(u8) -> bool,
) -> bool {
    len.contains(&s.len()) && s.bytes().all(ok)
}

pub(crate) fn is_locale(s: &str) -> bool {
    match s.split_once('-') {
        None => all_bytes(s, 2..=2, |b| b.is_ascii_lowercase()),
        Some((lang, region)) => {
            all_bytes(lang, 2..=2, |b| b.is_ascii_lowercase())
                && all_bytes(region, 2..=2, |b| b.is_ascii_uppercase())
        }
    }
}

impl NewMarket {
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
        if self.name.trim().is_empty() || self.name.chars().count() > 200 {
            return Err(invalid("invalid_name", "name must be 1-200 characters"));
        }
        if self.country_codes.is_empty()
            || self.country_codes.len() > 50
            || !self
                .country_codes
                .iter()
                .all(|c| all_bytes(c, 2..=2, |b| b.is_ascii_uppercase()))
        {
            return Err(invalid(
                "invalid_country_codes",
                "country_codes must be 1-50 ISO 3166-1 alpha-2 codes",
            ));
        }
        if !all_bytes(&self.currency, 3..=3, |b| b.is_ascii_uppercase()) {
            return Err(invalid(
                "invalid_currency",
                "currency must be an ISO 4217 code",
            ));
        }
        if self.locales.is_empty()
            || self.locales.len() > 20
            || !self.locales.iter().all(|l| is_locale(l))
        {
            return Err(invalid(
                "invalid_locales",
                "locales must be 1-20 tags like `cs` or `cs-CZ`",
            ));
        }
        if !self.locales.contains(&self.default_locale) {
            return Err(invalid(
                "invalid_default_locale",
                "default_locale must be one of locales",
            ));
        }
        Ok(())
    }
}

pub async fn list(tx: &mut TenantTx) -> Result<Vec<Market>, Error> {
    let rows = sqlx::query!(
        r#"SELECT id, code, name, country_codes, currency, default_locale, locales, tax_mode,
                  is_default, returns_days, returns_free, created_at,
                  EXISTS (SELECT 1 FROM orders o WHERE o.market_id = m.id) AS "has_orders!"
           FROM markets m ORDER BY is_default DESC, code"#
    )
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Market {
            id: r.id,
            code: r.code,
            name: r.name,
            country_codes: r.country_codes,
            currency: r.currency,
            default_locale: r.default_locale,
            locales: r.locales,
            tax_mode: TaxMode::parse(&r.tax_mode),
            is_default: r.is_default,
            returns: ReturnsOffer {
                days: r.returns_days,
                free: r.returns_free,
            },
            has_orders: r.has_orders,
            created_at: r.created_at,
        })
        .collect())
}

pub async fn shop_host(tx: &mut TenantTx) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar!(
        "SELECT d.hostname FROM platform.domains d JOIN markets m ON m.id = d.market_id
         WHERE d.tenant_id = $1 AND m.is_default AND d.verified_at IS NOT NULL
         ORDER BY d.is_primary DESC, d.created_at, d.hostname LIMIT 1",
        tx.tenant_id()
    )
    .fetch_optional(&mut **tx)
    .await?)
}

/// Creates a market, with a price list when the shop has none in its currency, records it in the
/// audit log and publishes `market.created`.
pub async fn create(tx: &mut TenantTx, actor: &str, m: &NewMarket) -> Result<Market, Error> {
    m.validate()?;
    let tenant_id = tx.tenant_id();
    let slug = sqlx::query_scalar!("SELECT slug FROM platform.tenants WHERE id = $1", tenant_id)
        .fetch_one(&mut **tx)
        .await?;
    crate::tenancy::account_label(&slug, &m.code, m.is_default)?;
    plans::ensure_room(tx, Limit::Markets).await?;
    if m.is_default {
        sqlx::query!("UPDATE markets SET is_default = false WHERE is_default")
            .execute(&mut **tx)
            .await?;
    }
    let row = sqlx::query!(
        "INSERT INTO markets (tenant_id, code, name, country_codes, currency, default_locale,
                              locales, tax_mode, is_default)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         RETURNING id, created_at",
        tenant_id,
        m.code,
        m.name.trim(),
        &m.country_codes,
        m.currency,
        m.default_locale,
        &m.locales,
        m.tax_mode.as_str(),
        m.is_default
    )
    .fetch_one(&mut **tx)
    .await
    .map_err(|e| {
        if unique_violation(&e) {
            Error::Conflict {
                code: "already_exists",
                detail: format!("market {} already exists", m.code),
            }
        } else {
            e.into()
        }
    })?;
    pricing::start_price_list(tx, actor, row.id, &m.currency, &m.default_locale).await?;
    let market = Market {
        id: row.id,
        code: m.code.clone(),
        name: m.name.trim().to_owned(),
        country_codes: m.country_codes.clone(),
        currency: m.currency.clone(),
        default_locale: m.default_locale.clone(),
        locales: m.locales.clone(),
        tax_mode: m.tax_mode,
        is_default: m.is_default,
        returns: ReturnsOffer::default(),
        has_orders: false,
        created_at: row.created_at,
    };
    audit::record(
        tx,
        actor,
        "market.created",
        "market",
        Some(&market.id.to_string()),
        &json!({ "after": market }),
    )
    .await?;
    platform::queue::publish(
        &mut **tx,
        "market.created",
        &json!({ "market_id": market.id, "code": market.code }),
    )
    .await?;
    Ok(market)
}

pub async fn update(
    tx: &mut TenantTx,
    actor: &str,
    id: Uuid,
    input: MarketUpdate,
) -> Result<Market, Error> {
    sqlx::query!("SELECT id FROM markets WHERE id = $1 FOR UPDATE", id)
        .fetch_optional(&mut **tx)
        .await?;
    let before = list(tx)
        .await?
        .into_iter()
        .find(|m| m.id == id)
        .ok_or(Error::NotFound)?;
    let after = Market {
        name: input
            .name
            .map_or_else(|| before.name.clone(), |n| n.trim().to_owned()),
        country_codes: input
            .country_codes
            .unwrap_or_else(|| before.country_codes.clone()),
        currency: input.currency.unwrap_or_else(|| before.currency.clone()),
        default_locale: input
            .default_locale
            .unwrap_or_else(|| before.default_locale.clone()),
        locales: input.locales.unwrap_or_else(|| before.locales.clone()),
        returns: input.returns.unwrap_or(before.returns),
        ..before.clone()
    };
    NewMarket {
        code: after.code.clone(),
        name: after.name.clone(),
        country_codes: after.country_codes.clone(),
        currency: after.currency.clone(),
        default_locale: after.default_locale.clone(),
        locales: after.locales.clone(),
        tax_mode: after.tax_mode,
        is_default: after.is_default,
    }
    .validate()?;
    after.returns.validate()?;
    let new_currency = after.currency != before.currency;
    if before.has_orders && (new_currency || after.country_codes != before.country_codes) {
        return Err(Error::Conflict {
            code: "market_has_orders",
            detail: "the currency and countries of a market with orders cannot change".into(),
        });
    }
    if new_currency {
        no_amounts_left(tx, id).await?;
    }
    sqlx::query!(
        "UPDATE markets SET name = $2, country_codes = $3, currency = $4, default_locale = $5,
                            locales = $6, returns_days = $7, returns_free = $8,
                            price_list_id = CASE WHEN currency = $4 THEN price_list_id END
         WHERE id = $1",
        id,
        after.name,
        &after.country_codes,
        after.currency,
        after.default_locale,
        &after.locales,
        after.returns.days,
        after.returns.free
    )
    .execute(&mut **tx)
    .await?;
    if new_currency {
        pricing::start_price_list(tx, actor, id, &after.currency, &after.default_locale).await?;
        let accounts = sqlx::query_scalar!(
            "UPDATE bank_accounts SET currency = $2, updated_at = now() WHERE market_id = $1
             RETURNING id",
            id,
            after.currency
        )
        .fetch_all(&mut **tx)
        .await?;
        for account in accounts {
            audit::record(
                tx,
                actor,
                "bank_account.configured",
                "bank_account",
                Some(&account.to_string()),
                &json!({ "market_id": id, "currency": after.currency }),
            )
            .await?;
        }
    }
    audit::record(
        tx,
        actor,
        "market.updated",
        "market",
        Some(&id.to_string()),
        &json!({ "before": before, "after": after }),
    )
    .await?;
    platform::queue::publish(
        &mut **tx,
        "market.updated",
        &json!({ "market_id": id, "code": after.code }),
    )
    .await?;
    Ok(after)
}

async fn no_amounts_left(tx: &mut TenantTx, id: Uuid) -> Result<(), Error> {
    let left = sqlx::query!(
        r#"SELECT EXISTS (SELECT 1 FROM variant_prices p
                          WHERE p.price_list_id = m.price_list_id) AS "prices!",
                  EXISTS (SELECT 1 FROM shipping_methods s
                          WHERE s.market_id = m.id
                            AND (s.price_minor > 0 OR s.cod_fee_minor > 0
                                 OR s.free_over_minor IS NOT NULL
                                 OR EXISTS (SELECT 1 FROM jsonb_array_elements(s.weight_tiers) t
                                            WHERE (t ->> 'price_minor')::bigint > 0)))
                      AS "shipping!",
                  EXISTS (SELECT 1 FROM flow_watches w
                          WHERE w.market_id = m.id AND w.target_minor IS NOT NULL
                            AND (w.status = 'confirmed'
                                 OR w.status = 'pending' AND w.confirm_expires_at > now()))
                      AS "watches!"
           FROM markets m WHERE m.id = $1"#,
        id
    )
    .fetch_one(&mut **tx)
    .await?;
    let (code, detail) = if left.prices {
        (
            "market_has_amounts",
            "the price list of the market has prices in the old currency",
        )
    } else if left.shipping {
        (
            "market_has_amounts",
            "the market has shipping prices in the old currency",
        )
    } else if left.watches {
        (
            "market_has_watches",
            "a shopper waits for a price in the old currency",
        )
    } else {
        return Ok(());
    };
    Err(Error::Conflict {
        code,
        detail: detail.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sk() -> NewMarket {
        NewMarket {
            code: "sk".into(),
            name: "Slovensko".into(),
            country_codes: vec!["SK".into()],
            currency: "EUR".into(),
            default_locale: "sk".into(),
            locales: vec!["sk".into(), "en-GB".into()],
            tax_mode: TaxMode::Gross,
            is_default: false,
        }
    }

    fn code_of(m: NewMarket) -> &'static str {
        m.validate().unwrap_err().code()
    }

    #[test]
    fn a_shop_can_start_in_every_country_with_our_vat() {
        let offered = HOME_MARKETS.map(|m| m.country);
        assert_eq!(offered, crate::tax::EU_COUNTRIES);
        for m in HOME_MARKETS {
            assert!(
                crate::content::legal::TEMPLATE_LOCALES.contains(&m.locale),
                "{}",
                m.country
            );
        }
    }

    #[test]
    fn accepts_valid_market() {
        assert!(sk().validate().is_ok());
    }

    #[test]
    fn rejects_invalid_fields() {
        assert_eq!(
            code_of(NewMarket {
                code: "SK".into(),
                ..sk()
            }),
            "invalid_code"
        );
        assert_eq!(
            code_of(NewMarket {
                name: " ".into(),
                ..sk()
            }),
            "invalid_name"
        );
        assert_eq!(
            code_of(NewMarket {
                country_codes: vec![],
                ..sk()
            }),
            "invalid_country_codes"
        );
        assert_eq!(
            code_of(NewMarket {
                country_codes: vec!["svk".into()],
                ..sk()
            }),
            "invalid_country_codes"
        );
        assert_eq!(
            code_of(NewMarket {
                currency: "eur".into(),
                ..sk()
            }),
            "invalid_currency"
        );
        assert_eq!(
            code_of(NewMarket {
                locales: vec!["sk_SK".into()],
                ..sk()
            }),
            "invalid_locales"
        );
        assert_eq!(
            code_of(NewMarket {
                default_locale: "cs".into(),
                ..sk()
            }),
            "invalid_default_locale"
        );
    }

    #[test]
    fn rejects_unknown_fields() {
        let err = serde_json::from_value::<NewMarket>(serde_json::json!({
            "code": "sk", "name": "SK", "country_codes": ["SK"], "currency": "EUR",
            "default_locale": "sk", "locales": ["sk"], "tenant_id": "x"
        }));
        assert!(err.is_err());
    }
}
