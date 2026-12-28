use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::ModuleKind;
use crate::audit;
use crate::carriers::{CarrierKind, Carriers, Field, Module, SENDER_LABEL, Settings, balikovna};
use crate::markets::invalid;
use crate::payments::Payments;
use crate::payments::{besteron, gopay, paypal, payu, tatrapay};
use crate::shipping;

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
    /// The part of the account that was refused: the currency of a point of sale, `BANK_TRANSFER`
    /// when the contract has no bank transfers, `ADDRESSES` when the PayPal app has no room for
    /// ours, one of Besteron's keys. GoPay: `API_RIGHTS`, `GOID`, or `GOID_NOT_PROVED` when the
    /// rest passed.
    pub part: Option<String>,
    /// The banks customers can pay from under the contract (TatraPay), or the codes of the ticked
    /// methods (Besteron).
    pub banks: Vec<String>,
    pub at: DateTime<Utc>,
}

fn aad(tenant: Uuid, kind: ModuleKind) -> Vec<u8> {
    format!("carrier:{tenant}:{}", kind.as_str()).into_bytes()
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

fn has_client_id(kind: ModuleKind) -> bool {
    matches!(
        kind,
        ModuleKind::Tatrapay | ModuleKind::Paypal | ModuleKind::Besteron | ModuleKind::Gopay
    )
}

async fn every_payment_is_final(tx: &mut TenantTx, kind: ModuleKind) -> Result<(), Error> {
    match kind {
        ModuleKind::Tatrapay => tatrapay::connection::every_payment_is_final(tx).await,
        ModuleKind::Paypal => paypal::connection::every_payment_is_final(tx).await,
        ModuleKind::Besteron => besteron::connection::every_payment_is_final(tx).await,
        ModuleKind::Gopay => gopay::connection::every_payment_is_final(tx).await,
        ModuleKind::Carrier(_) | ModuleKind::Payu => Ok(()),
    }
}

fn sealed_name(kind: ModuleKind) -> String {
    match kind {
        ModuleKind::Carrier(carrier) => format!("{carrier:?}"),
        ModuleKind::Payu => "Payu".into(),
        ModuleKind::Tatrapay => "Tatrapay".into(),
        ModuleKind::Paypal => "Paypal".into(),
        ModuleKind::Besteron => "Besteron".into(),
        ModuleKind::Gopay => "Gopay".into(),
    }
}

pub async fn configure(
    tx: &mut TenantTx,
    carriers: &Carriers,
    actor: &str,
    kind: impl Into<ModuleKind>,
    version: Option<DateTime<Utc>>,
    values: BTreeMap<String, String>,
) -> Result<Option<paypal::Left>, Error> {
    let kind = kind.into();
    let module = kind.module();
    let stored = stored_for_update(tx, kind).await?;
    if version.is_some() && version != stored.as_ref().map(|s| s.updated_at) {
        return Err(Error::Conflict {
            code: "carrier_account_changed",
            detail: "the account has another version by now; nothing was changed".into(),
        });
    }
    let blank = |f: &Field| values.get(f.key).is_none_or(|v| v.trim().is_empty());
    let mut kept_when_blank = module
        .fields
        .iter()
        .filter(|f| f.secret || f.group.is_some());
    let reads_stored = kept_when_blank.any(blank);
    let in_use = match kind {
        ModuleKind::Carrier(_)
        | ModuleKind::Tatrapay
        | ModuleKind::Paypal
        | ModuleKind::Besteron
        | ModuleKind::Gopay => Vec::new(),
        ModuleKind::Payu => payu::connection::awaited(tx).await?,
    };
    let stored = match stored {
        Some(s) if reads_stored || !in_use.is_empty() || has_client_id(kind) => {
            s.open(tx.tenant_id(), carriers.secrets()?, kind)?
        }
        _ => Settings::default(),
    };
    let mut settings = match kind {
        ModuleKind::Carrier(_)
        | ModuleKind::Tatrapay
        | ModuleKind::Paypal
        | ModuleKind::Besteron
        | ModuleKind::Gopay => settings_from(module, values, &stored)?,
        ModuleKind::Payu => Settings(payu::account(values, &stored.0)?),
    };
    let moved = |p: &&payu::connection::Awaited| {
        let key = payu::pos_key(&p.currency);
        let had = stored.0.get(&key);
        had.is_some() && had != settings.0.get(&key)
    };
    if let Some(payment) = in_use.iter().find(moved) {
        return Err(payu::connection::in_use(payment));
    }
    let had = stored.0.get("client_id");
    let other_client = had.is_some() && had != settings.0.get("client_id");
    if other_client {
        every_payment_is_final(tx, kind).await?;
    }
    let left = left_at_provider(tx, carriers, kind).await?;
    let same_app = |left: &paypal::Left| {
        left.account.get(paypal::CLIENT_ID).map(String::as_str)
            == Some(settings.get(paypal::CLIENT_ID))
    };
    let left = left.filter(|left| !same_app(left));
    if left.is_some() {
        store_address(tx, None).await?;
    }
    let public_key = (module.public_key)(&settings);
    let takes_cash =
        kind != ModuleKind::Carrier(CarrierKind::Balikovna) || balikovna::takes_cash(&settings);
    let sender_label = settings.0.remove(SENDER_LABEL.key);
    let sender_label = sender_label.unwrap_or_else(|| module.key.to_owned());
    let sealed = serde_json::to_vec(&HashMap::from([(sealed_name(kind), settings.0)]))
        .map_err(|e| Error::Internal(e.to_string()))?;
    let sealed = carriers
        .secrets()?
        .seal(&sealed, &aad(tx.tenant_id(), kind));
    sqlx::query!(
        "INSERT INTO carrier_accounts (tenant_id, carrier, credentials, public_key, sender_label,
             updated_by, takes_cash)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         ON CONFLICT (tenant_id, carrier) DO UPDATE SET credentials = EXCLUDED.credentials,
             public_key = EXCLUDED.public_key, sender_label = EXCLUDED.sender_label,
             updated_by = EXCLUDED.updated_by, updated_at = now(),
             takes_cash = EXCLUDED.takes_cash,
             check_result = NULL, checked_at = NULL, check_part = NULL, check_banks = '{}'",
        tx.tenant_id(),
        module.key,
        sealed,
        public_key,
        sender_label,
        actor,
        takes_cash
    )
    .execute(&mut **tx)
    .await?;
    if kind == ModuleKind::Carrier(CarrierKind::Balikovna) {
        shipping::changed(tx).await?;
    }
    audit::record(
        tx,
        actor,
        "carrier_account.updated",
        "carrier_account",
        Some(module.key),
        &json!({ "carrier": module.key, "sender_label": sender_label }),
    )
    .await?;
    Ok(left)
}

/// What has to be removed at the provider once the stored account is gone. An account that cannot
/// be opened any more leaves its address there.
pub async fn left_at_provider(
    tx: &mut TenantTx,
    carriers: &Carriers,
    kind: ModuleKind,
) -> Result<Option<paypal::Left>, Error> {
    if kind != ModuleKind::Paypal {
        return Ok(None);
    }
    let (Some(stored), Some(address)) = (stored_for_update(tx, kind).await?, address(tx).await?)
    else {
        return Ok(None);
    };
    let account = stored.open(tx.tenant_id(), carriers.secrets()?, kind);
    let account = account
        .inspect_err(|e| tracing::warn!(error = %e, "PayPal account not opened"))
        .unwrap_or_default();
    Ok(Some(paypal::Left {
        account: account.0,
        address,
    }))
}

async fn address(tx: &mut TenantTx) -> Result<Option<String>, Error> {
    let id = sqlx::query_scalar!(
        "SELECT hook_id FROM carrier_accounts WHERE carrier = $1",
        ModuleKind::Paypal.as_str()
    );
    Ok(id.fetch_optional(&mut **tx).await?.flatten())
}

async fn store_address(tx: &mut TenantTx, new: Option<&paypal::Address>) -> Result<(), Error> {
    sqlx::query!(
        "UPDATE carrier_accounts SET hook_id = $2, hook_hash = $3 WHERE carrier = $1",
        ModuleKind::Paypal.as_str(),
        new.map(|a| a.id.as_str()),
        new.map(|a| a.hash.as_slice())
    )
    .execute(&mut **tx)
    .await?;
    Ok(())
}

pub async fn remove(
    tx: &mut TenantTx,
    actor: &str,
    kind: impl Into<ModuleKind>,
) -> Result<(), Error> {
    let kind = kind.into();
    if kind == ModuleKind::Payu
        && let Some(payment) = payu::connection::awaited(tx).await?.first()
    {
        return Err(payu::connection::in_use(payment));
    }
    every_payment_is_final(tx, kind).await?;
    sqlx::query!(
        "DELETE FROM carrier_accounts WHERE carrier = $1",
        kind.as_str()
    )
    .execute(&mut **tx)
    .await?;
    sqlx::query!(
        "DELETE FROM enabled_carriers WHERE carrier = $1",
        kind.as_str()
    )
    .execute(&mut **tx)
    .await?;
    audit::record(
        tx,
        actor,
        "carrier_account.removed",
        "carrier_account",
        Some(kind.as_str()),
        &json!({ "carrier": kind.as_str() }),
    )
    .await?;
    if matches!(kind, ModuleKind::Carrier(_)) {
        shipping::changed(tx).await?;
    }
    Ok(())
}

pub(crate) struct Stored {
    credentials: Vec<u8>,
    sender_label: String,
    check_result: Option<String>,
    updated_at: DateTime<Utc>,
}

impl Stored {
    pub(crate) fn open(
        &self,
        tenant: Uuid,
        secrets: &SecretBox,
        kind: ModuleKind,
    ) -> Result<Settings, Error> {
        let plain = secrets
            .open(&self.credentials, &aad(tenant, kind))
            .map_err(|e| Error::Internal(e.to_string()))?;
        let secrets: HashMap<String, BTreeMap<String, String>> =
            serde_json::from_slice(&plain).map_err(|e| Error::Internal(e.to_string()))?;
        let mut settings = Settings(secrets.into_values().flatten().collect());
        settings.set(SENDER_LABEL.key, self.sender_label.clone());
        Ok(settings)
    }
}

pub(crate) async fn stored(tx: &mut TenantTx, kind: ModuleKind) -> Result<Option<Stored>, Error> {
    Ok(sqlx::query_as!(
        Stored,
        "SELECT credentials, sender_label, check_result, updated_at FROM carrier_accounts
         WHERE carrier = $1",
        kind.as_str()
    )
    .fetch_optional(&mut **tx)
    .await?)
}

pub(crate) async fn opened(
    tx: &mut TenantTx,
    secrets: &SecretBox,
    kind: ModuleKind,
) -> Result<Option<BTreeMap<String, String>>, Error> {
    let Some(stored) = stored(tx, kind).await? else {
        return Ok(None);
    };
    Ok(Some(stored.open(tx.tenant_id(), secrets, kind)?.0))
}

async fn stored_for_update(tx: &mut TenantTx, kind: ModuleKind) -> Result<Option<Stored>, Error> {
    Ok(sqlx::query_as!(
        Stored,
        "SELECT credentials, sender_label, check_result, updated_at FROM carrier_accounts
         WHERE carrier = $1 FOR UPDATE",
        kind.as_str()
    )
    .fetch_optional(&mut **tx)
    .await?)
}

pub(crate) fn not_configured(kind: ModuleKind) -> Error {
    Error::Conflict {
        code: "carrier_not_configured",
        detail: format!("set up the {} account first", kind.as_str()),
    }
}

pub async fn check(
    db: &sqlx::PgPool,
    carriers: &Carriers,
    payments: &Payments,
    tenant_id: Uuid,
    kind: ModuleKind,
) -> Result<CheckResult, Error> {
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let stored = stored(&mut tx, kind)
        .await?
        .ok_or_else(|| not_configured(kind))?;
    let known = address(&mut tx).await?;
    tx.commit().await?;
    let settings = stored.open(tenant_id, carriers.secrets()?, kind)?;
    let mut banks = Vec::new();
    let mut registered = None;
    let (result, part) = match kind {
        ModuleKind::Carrier(kind) => match carriers.check(kind, &settings).await {
            Ok(()) => (CheckResult::Passed, None),
            Err(Error::Validation { .. }) => (CheckResult::Refused, None),
            Err(Error::Unavailable(_)) => (CheckResult::Unreachable, None),
            Err(e) => return Err(e),
        },
        ModuleKind::Payu => {
            let payu = payments.payu.as_ref();
            let payu = payu.ok_or_else(|| Error::Unavailable("PayU is not configured".into()))?;
            match payu.check(&settings.0).await {
                payu::Checked::Passed => (CheckResult::Passed, None),
                payu::Checked::Refused(currency) => (CheckResult::Refused, Some(currency.code())),
                payu::Checked::Unreachable => (CheckResult::Unreachable, None),
            }
        }
        ModuleKind::Tatrapay => {
            let bank = payments.tatrapay.as_ref();
            let bank =
                bank.ok_or_else(|| Error::Unavailable("TatraPay is not configured".into()))?;
            match bank.check(&settings.0).await {
                tatrapay::Checked::Passed { banks: allowed } => {
                    banks = allowed;
                    (CheckResult::Passed, None)
                }
                tatrapay::Checked::Refused => (CheckResult::Refused, None),
                tatrapay::Checked::NoTransfers => (CheckResult::Refused, Some(tatrapay::TRANSFER)),
                tatrapay::Checked::Unreachable => (CheckResult::Unreachable, None),
            }
        }
        ModuleKind::Paypal => {
            let paypal = payments.paypal.as_ref();
            let paypal =
                paypal.ok_or_else(|| Error::Unavailable("PayPal is not configured".into()))?;
            match paypal.check(&settings.0, tenant_id, known.as_deref()).await {
                paypal::Checked::Passed(new) => {
                    registered = new;
                    (CheckResult::Passed, None)
                }
                paypal::Checked::Refused => (CheckResult::Refused, None),
                paypal::Checked::NoRoom => (CheckResult::Refused, Some(paypal::ADDRESSES)),
                paypal::Checked::Unreachable => (CheckResult::Unreachable, None),
            }
        }
        ModuleKind::Besteron => {
            let besteron = payments.besteron.as_ref();
            let besteron =
                besteron.ok_or_else(|| Error::Unavailable("Besteron is not configured".into()))?;
            match besteron.check(&settings.0).await {
                besteron::Checked::Passed => {
                    banks = besteron::codes(&settings.0);
                    (CheckResult::Passed, None)
                }
                besteron::Checked::Refused(field) => (CheckResult::Refused, Some(field)),
                besteron::Checked::Unreachable => (CheckResult::Unreachable, None),
            }
        }
        ModuleKind::Gopay => {
            let gopay = payments.gopay.as_ref();
            let gopay =
                gopay.ok_or_else(|| Error::Unavailable("GoPay is not configured".into()))?;
            match gopay.check(&settings.0).await {
                gopay::Checked::Passed => (CheckResult::Passed, None),
                gopay::Checked::GoidNotProved => (CheckResult::Passed, Some("GOID_NOT_PROVED")),
                gopay::Checked::WrongKeys => (CheckResult::Refused, None),
                gopay::Checked::NoPayments => (CheckResult::Refused, Some("API_RIGHTS")),
                gopay::Checked::WrongGoid => (CheckResult::Refused, Some("GOID")),
                gopay::Checked::Unreachable => (CheckResult::Unreachable, None),
            }
        }
    };
    let mut tx = platform::db::tenant_tx(db, tenant_id).await?;
    let same_account = sqlx::query!(
        "UPDATE carrier_accounts SET check_result = $3, check_part = $4, checked_at = now(),
             check_banks = CASE WHEN $3 = 'unreachable' THEN check_banks ELSE $5 END
         WHERE carrier = $1 AND credentials = $2",
        kind.as_str(),
        stored.credentials,
        result.as_str(),
        part,
        &banks
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        > 0;
    if same_account && registered.is_some() {
        store_address(&mut tx, registered.as_ref()).await?;
    }
    tx.commit().await?;
    if !same_account {
        return Err(Error::Conflict {
            code: "carrier_account_changed",
            detail: "the account changed during the check; check it again".into(),
        });
    }
    Ok(result)
}

pub async fn enabled(tx: &mut TenantTx) -> Result<Vec<ModuleKind>, Error> {
    let keys = sqlx::query_scalar!("SELECT carrier FROM enabled_carriers")
        .fetch_all(&mut **tx)
        .await?;
    Ok(keys.iter().filter_map(|key| known(key)).collect())
}

pub(crate) async fn without_cash(tx: &mut TenantTx) -> Result<Vec<ModuleKind>, Error> {
    let keys = sqlx::query_scalar!("SELECT carrier FROM carrier_accounts WHERE NOT takes_cash")
        .fetch_all(&mut **tx)
        .await?;
    Ok(keys.iter().filter_map(|key| known(key)).collect())
}

pub async fn set_enabled(
    tx: &mut TenantTx,
    actor: &str,
    kind: impl Into<ModuleKind>,
    on: bool,
) -> Result<(), Error> {
    let kind = kind.into();
    if enabled(tx).await?.contains(&kind) == on {
        return Ok(());
    }
    if on {
        let account = stored_for_update(tx, kind)
            .await?
            .ok_or_else(|| not_configured(kind))?;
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
            kind.as_str()
        )
        .execute(&mut **tx)
        .await?;
    } else {
        sqlx::query!(
            "DELETE FROM enabled_carriers WHERE carrier = $1",
            kind.as_str()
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
        Some(kind.as_str()),
        &json!({ "carrier": kind.as_str() }),
    )
    .await?;
    if matches!(kind, ModuleKind::Carrier(_)) {
        shipping::changed(tx).await?;
    }
    Ok(())
}

type AccountState = (
    Option<DateTime<Utc>>,
    Option<AccountCheck>,
    BTreeMap<String, String>,
);

/// The version of each stored account, its check, and its values that are not secret.
pub async fn states(
    tx: &mut TenantTx,
    carriers: Option<&Carriers>,
) -> Result<HashMap<ModuleKind, AccountState>, Error> {
    let tenant = tx.tenant_id();
    sqlx::query!(
        "SELECT carrier, credentials, sender_label, check_result, check_part, check_banks,
                checked_at, updated_at
         FROM carrier_accounts"
    )
    .fetch_all(&mut **tx)
    .await?
    .into_iter()
    .filter_map(|r| known(&r.carrier).map(|kind| (kind, r)))
    .map(|(kind, r)| {
        let check = match (r.check_result, r.checked_at) {
            (Some(result), Some(at)) => Some(AccountCheck {
                result: CheckResult::parse(&result)?,
                part: r.check_part,
                banks: r.check_banks,
                at,
            }),
            _ => None,
        };
        let stored = Stored {
            credentials: r.credentials,
            sender_label: r.sender_label,
            check_result: None,
            updated_at: r.updated_at,
        };
        let mut settings = carriers
            .and_then(|c| {
                let opened = c.secrets().and_then(|s| stored.open(tenant, s, kind));
                opened
                    .inspect_err(|e| tracing::warn!(?kind, error = %e, "account not shown"))
                    .ok()
            })
            .unwrap_or_default();
        settings.set(SENDER_LABEL.key, stored.sender_label);
        let shown = |key: &str| {
            let mut fields = kind.module().fields.iter();
            fields.any(|f| f.key == key && !f.secret)
        };
        settings.0.retain(|key, _| shown(key));
        Ok((kind, (Some(r.updated_at), check, settings.0)))
    })
    .collect()
}

fn known(key: &str) -> Option<ModuleKind> {
    let kind = ModuleKind::parse(key);
    if kind.is_none() {
        tracing::warn!(key, "stored module is not known to this version");
    }
    kind
}
