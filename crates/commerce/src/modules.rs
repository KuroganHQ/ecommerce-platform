pub mod accounts;

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use utoipa::ToSchema;

use accounts::AccountCheck;

use crate::carriers::{CarrierKind, Carriers, Field, Module};
use crate::money::Currency;
use crate::payments::{self, MethodKind, Payments, besteron, gopay, paypal, payu, tatrapay};
use crate::tax::EU_COUNTRIES;

const PAYMENT_CURRENCIES: &[Currency] = &[
    Currency::Czk,
    Currency::Dkk,
    Currency::Eur,
    Currency::Huf,
    Currency::Pln,
    Currency::Ron,
    Currency::Sek,
];

const PAYMENTS: [MethodKind; 3] = [
    MethodKind::Stripe,
    MethodKind::BankTransfer,
    MethodKind::Cod,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModuleKind {
    Carrier(CarrierKind),
    Payu,
    Tatrapay,
    Paypal,
    Besteron,
    Gopay,
}

impl From<CarrierKind> for ModuleKind {
    fn from(carrier: CarrierKind) -> Self {
        Self::Carrier(carrier)
    }
}

impl ModuleKind {
    pub fn all() -> impl Iterator<Item = Self> {
        let carriers = CarrierKind::ALL.into_iter().map(Self::Carrier);
        carriers.chain([
            Self::Payu,
            Self::Tatrapay,
            Self::Paypal,
            Self::Besteron,
            Self::Gopay,
        ])
    }

    pub fn module(self) -> &'static Module {
        match self {
            Self::Carrier(carrier) => carrier.module(),
            Self::Payu => &payu::MODULE,
            Self::Tatrapay => &tatrapay::MODULE,
            Self::Paypal => &paypal::MODULE,
            Self::Besteron => &besteron::MODULE,
            Self::Gopay => &gopay::MODULE,
        }
    }

    fn group(self) -> ModuleGroup {
        match self {
            Self::Carrier(_) => ModuleGroup::Delivery,
            Self::Payu | Self::Tatrapay | Self::Paypal | Self::Besteron | Self::Gopay => {
                ModuleGroup::Payment
            }
        }
    }

    pub fn as_str(self) -> &'static str {
        self.module().key
    }

    pub fn parse(key: &str) -> Option<Self> {
        Self::all().find(|kind| kind.as_str() == key)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ModuleGroup {
    Payment,
    Delivery,
}

/// Names and help texts are translations by `key`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ModuleState {
    pub key: &'static str,
    pub group: ModuleGroup,
    /// Codes of the payment or shipping methods it offers.
    pub services: Vec<&'static str>,
    pub countries: &'static [&'static str],
    pub currencies: &'static [Currency],
    /// The fields of its account, in the order of the form.
    pub fields: &'static [Field],
    /// Whether the connection can be checked.
    pub can_check: bool,
    /// Whether the merchant can choose a test mode here. False for Stripe: the installation
    /// fixes its mode.
    pub test_mode: bool,
    pub set_up: bool,
    /// The last check of the present account; absent when it was not checked since it changed.
    pub check: Option<AccountCheck>,
    /// Whether the shop has it switched on. Cash on delivery can be on while no offered shipping
    /// method allows it.
    pub enabled: bool,
    /// Whether customers can use it once it is on. False while this installation takes no
    /// payments with it.
    pub open_to_customers: bool,
    /// The version of the stored account, for the next save. A check does not change it.
    pub account_version: Option<DateTime<Utc>>,
    /// The stored values of the fields that are not secret.
    pub settings: BTreeMap<String, String>,
    /// The address the merchant registers at the provider: customers come back to it (TatraPay).
    pub return_url: Option<String>,
}

pub async fn list(
    tx: &mut TenantTx,
    payments: &Payments,
    carriers: Option<&Carriers>,
) -> Result<Vec<ModuleState>, Error> {
    let mut out = payment_modules(tx, payments).await?;
    let mut states = accounts::states(tx, carriers).await?;
    let on = accounts::enabled(tx).await?;
    for kind in ModuleKind::all() {
        let module = kind.module();
        let state = states.remove(&kind);
        let set_up = state.is_some();
        let (account_version, check, settings) = state.unwrap_or_default();
        out.push(ModuleState {
            key: module.key,
            group: kind.group(),
            services: module.services.iter().map(|s| s.as_str()).collect(),
            countries: module.countries,
            currencies: module.currencies,
            fields: module.fields,
            can_check: true,
            test_mode: module.test_mode,
            set_up,
            check,
            enabled: on.contains(&kind),
            open_to_customers: match kind {
                ModuleKind::Carrier(_) => true,
                ModuleKind::Payu => payments.available(MethodKind::Payu),
                ModuleKind::Tatrapay => payments.available(MethodKind::Tatrapay),
                ModuleKind::Paypal => payments.available(MethodKind::Paypal),
                ModuleKind::Besteron => payments.available(MethodKind::Besteron),
                ModuleKind::Gopay => payments.available(MethodKind::Gopay),
            },
            account_version,
            settings,
            return_url: match kind {
                ModuleKind::Tatrapay => payments
                    .tatrapay
                    .as_ref()
                    .and_then(|bank| bank.return_url()),
                ModuleKind::Carrier(_)
                | ModuleKind::Payu
                | ModuleKind::Paypal
                | ModuleKind::Besteron
                | ModuleKind::Gopay => None,
            }
            .map(str::to_owned),
        });
    }
    Ok(out)
}

async fn payment_modules(
    tx: &mut TenantTx,
    payments: &Payments,
) -> Result<Vec<ModuleState>, Error> {
    let mut methods = Vec::new();
    for market in crate::markets::list(tx).await? {
        methods.extend(payments::methods(tx, payments, market.id).await?);
    }
    let of = |kind: MethodKind| methods.iter().filter(move |m| m.kind == kind);
    Ok(PAYMENTS
        .into_iter()
        .map(|kind| ModuleState {
            key: kind.as_str(),
            group: ModuleGroup::Payment,
            services: vec![kind.as_str()],
            countries: &EU_COUNTRIES,
            currencies: PAYMENT_CURRENCIES,
            fields: &[],
            can_check: false,
            test_mode: false,
            set_up: of(kind).any(|m| m.available),
            check: None,
            enabled: of(kind).any(|m| m.available && m.enabled),
            open_to_customers: true,
            account_version: None,
            settings: BTreeMap::new(),
            return_url: None,
        })
        .collect())
}

pub async fn one(
    tx: &mut TenantTx,
    payments: &Payments,
    carriers: Option<&Carriers>,
    kind: ModuleKind,
) -> Result<ModuleState, Error> {
    list(tx, payments, carriers)
        .await?
        .into_iter()
        .find(|m| m.key == kind.as_str())
        .ok_or(Error::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_module_has_its_texts_in_the_admin() {
        let texts = include_str!("../../../apps/admin/src/i18n/en.ts");
        let section = |name: &str| {
            let start = texts.find(&format!("\n  {name}: {{")).expect(name);
            let end = texts[start..].find("\n  },").expect(name);
            &texts[start..start + end]
        };
        let expect = |name: &str, key: &str| {
            assert!(
                section(name).contains(&format!("\n    {key}:")),
                "{name}.{key}: no text in apps/admin/src/i18n"
            );
        };
        for kind in ModuleKind::all() {
            let module = kind.module();
            for part in ["name", "about"] {
                expect("modules", &format!("{}_{part}", module.key));
            }
            for field in module.fields {
                let group = field.group.map(|c| c.code().to_lowercase() + "_");
                let part = field
                    .key
                    .trim_start_matches(group.as_deref().unwrap_or_default());
                expect("modules", &format!("{}_{part}_label", module.key));
                expect("modules", &format!("{}_{part}_help", module.key));
            }
            for service in module.services {
                expect("carriers", service.as_str());
            }
        }
        for payment in PAYMENTS {
            expect("paymentKinds", payment.as_str());
            expect("payments", &format!("about_{}", payment.as_str()));
        }
    }
}
