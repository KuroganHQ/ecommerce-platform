use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::audit;
use crate::carriers::{CarrierKind, Carriers, Module, SENDER_LABEL, Settings};
use crate::markets::invalid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckResult {
    Passed,
    /// The carrier answered that it does not accept the account.
    Refused,
    /// The carrier gave no usable answer.
    Unreachable,
}

impl CheckResult {
    fn as_str(self) -> &'static str {
        match self {
            Self::Passed => "passed",
            Self::Refused => "refused",
            Self::Unreachable => "unreachable",
        }
    }

    fn parse(s: &str) -> Result<Self, Error> {
        [Self::Passed, Self::Refused, Self::Unreachable]
            .into_iter()
            .find(|r| r.as_str() == s)
            .ok_or_else(|| Error::Internal(format!("unknown check result {s}")))
    }
}

/// The last connection check of the stored account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct AccountCheck {
    pub result: CheckResult,
    pub at: DateTime<Utc>,
}

fn aad(tenant: Uuid, carrier: CarrierKind) -> Vec<u8> {
    format!("carrier:{tenant}:{}", carrier.as_str()).into_bytes()
}

pub(crate) fn refused(field: &str, detail: impl Into<String>) -> Error {
    invalid("invalid_carrier_account", detail).in_field(field)
}

fn settings_from(
    module: &Module,
    mut values: BTreeMap<String, String>,
    stored: &Settings,
) -> Result<Settings, Error> {
    let mut settings = Settings::default();
    for f in module.fields {
        let sent = values.remove(f.key).unwrap_or_default();
        let mut value = sent.trim();
        if value.is_empty() && f.secret {
            value = stored.get(f.key);
        }
        if value.is_empty() && !f.required {
            continue;
        }
        if !(f.min_length..=f.max_length).contains(&value.chars().count()) {
            return Err(refused(
                f.key,
                format!("{}-{} characters", f.min_length, f.max_length),
            ));
        }
        settings.set(f.key, value.to_owned());
    }
    if let Some(key) = values.keys().next() {
        return Err(invalid(
            "invalid_carrier_account",
            format!("{key}: not a field of this carrier"),
        ));
    }
    (module.normalize)(&mut settings)?;
    Ok(settings)
}

pub async fn configure(
    tx: &mut TenantTx,
    carriers: &Carriers,
    actor: &str,
    carrier: CarrierKind,
    values: BTreeMap<String, String>,
) -> Result<(), Error> {
    let module = carrier.module();
    let keeps_a_secret = module
        .fields
        .iter()
        .any(|f| f.secret && values.get(f.key).is_none_or(|v| v.trim().is_empty()));
    let stored = match stored_for_update(tx, carrier).await? {
        Some(s) if keeps_a_secret => s.open(tx.tenant_id(), carriers, carrier)?,
        _ => Settings::default(),
    };
    let mut settings = settings_from(module, values, &stored)?;
    let public_key = (module.public_key)(&settings);
    let sender_label = settings.0.remove(SENDER_LABEL.key).unwrap_or_default();
    let sealed = serde_json::to_vec(&HashMap::from([(format!("{carrier:?}"), settings.0)]))
        .map_err(|e| Error::Internal(e.to_string()))?;
    let sealed = carriers
        .secrets()?
        .seal(&sealed, &aad(tx.tenant_id(), carrier));
    sqlx::query!(
        "INSERT INTO carrier_accounts (tenant_id, carrier, credentials, public_key, sender_label,
             updated_by)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (tenant_id, carrier) DO UPDATE SET credentials = EXCLUDED.credentials,
             public_key = EXCLUDED.public_key, sender_label = EXCLUDED.sender_label,
             updated_by = EXCLUDED.updated_by, updated_at = now(),
             check_result = NULL, checked_at = NULL",
        tx.tenant_id(),
        module.key,
        sealed,
        public_key,
        sender_label,
        actor
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "carrier_account.updated",
        "carrier_account",
        Some(module.key),
        &json!({ "carrier": carrier, "sender_label": sender_label }),
    )
    .await?;
    Ok(())
}

pub async fn remove(tx: &mut TenantTx, actor: &str, carrier: CarrierKind) -> Result<(), Error> {
    sqlx::query!(
        "DELETE FROM carrier_accounts WHERE carrier = $1",
        carrier.as_str()
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        "DELETE FROM enabled_carriers WHERE carrier = $1",
        carrier.as_str()
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "carrier_account.removed",
        "carrier_account",
        Some(carrier.as_str()),
        &json!({ "carrier": carrier }),
    )
    .await?;
    Ok(())
}

pub(crate) struct Stored {
    credentials: Vec<u8>,
    sender_label: String,
    check_result: Option<String>,
}

impl Stored {
    pub(crate) fn open(
        &self,
        tenant: Uuid,
        carriers: &Carriers,
        carrier: CarrierKind,
    ) -> Result<Settings, Error> {
        let plain = carriers
            .secrets()?
            .open(&self.credentials, &aad(tenant, carrier))
            .map_err(|e| Error::Internal(e.to_string()))?;
        let secrets: HashMap<String, BTreeMap<String, String>> =
            serde_json::from_slice(&plain).map_err(|e| Error::Internal(e.to_string()))?;
        let mut settings = Settings(secrets.into_values().flatten().collect());
        settings.set(SENDER_LABEL.key, self.sender_label.clone());
        Ok(settings)
    }
}

pub(crate) async fn stored(
    tx: &mut TenantTx,
    carrier: CarrierKind,
) -> Result<Option<Stored>, Error> {
    Ok(sqlx::query_as!(
        Stored,
        "SELECT credentials, sender_label, check_result FROM carrier_accounts
         WHERE carrier = $1",
        carrier.as_str()
    )
    .fetch_optional(&mut **tx)
    .await?)
}

async fn stored_for_update(
    tx: &mut TenantTx,
    carrier: CarrierKind,
) -> Result<Option<Stored>, Error> {
    Ok(sqlx::query_as!(
        Stored,
        "SELECT credentials, sender_label, check_result FROM carrier_accounts
         WHERE carrier = $1 FOR UPDATE",
        carrier.as_str()
    )
    .fetch_optional(&mut **tx)
    .await?)
}

pub(crate) fn not_configured(carrier: CarrierKind) -> Error {
    Error::Conflict {
        code: "carrier_not_configured",
        detail: format!("set up the {} account first", carrier.as_str()),
    }
}

pub async fn check(
    db: &sqlx::PgPool,
    carriers: &Carriers,
    tenant_id: Uuid,
    carrier: CarrierKind,
) -> Result<CheckResult, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let stored = stored(&mut tx, carrier)
        .await?
        .ok_or_else(|| not_configured(carrier))?;
    tx.commit().await?;
    let settings = stored.open(tenant_id, carriers, carrier)?;
    let result = match carriers.check(carrier, &settings).await {
        Ok(()) => CheckResult::Passed,
        Err(Error::Validation { .. }) => CheckResult::Refused,
        Err(Error::Unavailable(_)) => CheckResult::Unreachable,
        Err(e) => return Err(e),
    };
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let same_account = sqlx::query!(
        "UPDATE carrier_accounts SET check_result = $3, checked_at = now()
         WHERE carrier = $1 AND credentials = $2",
        carrier.as_str(),
        stored.credentials,
        result.as_str()
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    tx.commit().await?;
    if !same_account {
        return Err(Error::Conflict {
            code: "carrier_account_changed",
            detail: "the account changed during the check; check it again".into(),
        });
    }
    Ok(result)
}

pub async fn enabled(tx: &mut TenantTx) -> Result<Vec<CarrierKind>, Error> {
    let keys = sqlx::query_scalar!("SELECT carrier FROM enabled_carriers")
        .fetch_all(&mut **tx)
        .await?;
    Ok(keys.iter().filter_map(|key| known(key)).collect())
}

pub async fn set_enabled(
    tx: &mut TenantTx,
    actor: &str,
    carrier: CarrierKind,
    on: bool,
) -> Result<(), Error> {
    if enabled(tx).await?.contains(&carrier) == on {
        return Ok(());
    }
    if on {
        let account = stored_for_update(tx, carrier)
            .await?
            .ok_or_else(|| not_configured(carrier))?;
        if account.check_result.as_deref() != Some(CheckResult::Passed.as_str()) {
            return Err(Error::Conflict {
                code: "carrier_not_checked",
                detail: "check the connection of the present account first".into(),
            });
        }
        sqlx::query!(
            "INSERT INTO enabled_carriers (tenant_id, carrier) VALUES ($1, $2)
             ON CONFLICT DO NOTHING",
            tx.tenant_id(),
            carrier.as_str()
        )
        .execute(&mut **tx)
        .await?;
    } else {
        sqlx::query!(
            "DELETE FROM enabled_carriers WHERE carrier = $1",
            carrier.as_str()
        )
        .execute(&mut **tx)
        .await?;
    }
    audit::record(
        tx,
        actor,
        if on {
            "carrier_account.switched_on"
        } else {
            "carrier_account.switched_off"
        },
        "carrier_account",
        Some(carrier.as_str()),
        &json!({ "carrier": carrier }),
    )
    .await?;
    Ok(())
}

/// The check of each stored account, and its values that are not secret.
pub async fn states(
    tx: &mut TenantTx,
    carriers: Option<&Carriers>,
) -> Result<HashMap<CarrierKind, (Option<AccountCheck>, BTreeMap<String, String>)>, Error> {
    let tenant = tx.tenant_id();
    sqlx::query!(
        "SELECT carrier, credentials, sender_label, check_result, checked_at
         FROM carrier_accounts"
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .filter_map(|r| known(&r.carrier).map(|carrier| (carrier, r)))
    .map(|(carrier, r)| {
        let check = match (r.check_result, r.checked_at) {
            (Some(result), Some(at)) => Some(AccountCheck {
                result: CheckResult::parse(&result)?,
                at,
            }),
            _ => None,
        };
        let stored = Stored {
            credentials: r.credentials,
            sender_label: r.sender_label,
            check_result: None,
        };
        let mut settings = carriers
            .and_then(|c| {
                let opened = stored.open(tenant, c, carrier);
                opened
                    .inspect_err(|e| tracing::warn!(?carrier, error = %e, "account not shown"))
                    .ok()
            })
            .unwrap_or_default();
        settings.set(SENDER_LABEL.key, stored.sender_label);
        let shown = |key: &str| {
            let mut fields = carrier.module().fields.iter();
            fields.any(|f| f.key == key && !f.secret)
        };
        settings.0.retain(|key, _| shown(key));
        Ok((carrier, (check, settings.0)))
    })
    .collect()
}

fn known(key: &str) -> Option<CarrierKind> {
    let carrier = CarrierKind::parse(key);
    if carrier.is_none() {
        tracing::warn!(key, "stored carrier is not known to this version");
    }
    carrier
}
