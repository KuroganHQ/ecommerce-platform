use std::time::Duration;

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use uuid::Uuid;

use crate::carriers::{
    Account, Announced, Carriers, Label, MAYBE_SENT, Settled, ShipmentRequest, TIMEOUT, TakenBack,
};
use crate::fulfillment::withdrawn;
use crate::shipping::Carrier;

const NOT_LOADED: &str = "label_not_loaded";
const MAYBE_BOUGHT: &str = "carrier_state_unknown";
const CLAIM: Duration = TIMEOUT.saturating_mul(3);

pub(crate) struct Claimed {
    pub at: DateTime<Utc>,
    pub parcel: Option<String>,
    pub maybe_bought: bool,
}

pub(crate) async fn claim(tx: &mut TenantTx, shipment: Uuid) -> Result<Claimed, Error> {
    sqlx::query_as!(
        Claimed,
        r#"UPDATE shipments s SET updated_at = clock_timestamp(), carrier_status = NULL
         FROM (SELECT id, carrier_status FROM shipments WHERE id = $1 FOR UPDATE) before
         WHERE s.id = before.id AND s.status = 'creating'
           AND (s.carrier_status IS NOT NULL
                OR s.updated_at < clock_timestamp() - make_interval(secs => $2))
         RETURNING s.updated_at AS at, s.carrier_ref AS parcel,
                   s.carrier_ref IS NOT NULL
                       AND coalesce(before.carrier_status, $3) = $3 AS "maybe_bought!""#,
        shipment,
        CLAIM.as_secs_f64(),
        MAYBE_BOUGHT
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or_else(in_progress)
}

fn in_progress() -> Error {
    Error::Conflict {
        code: "label_in_progress",
        detail: "the label is being created".into(),
    }
}

pub(crate) struct Run<'a> {
    pub db: &'a sqlx::PgPool,
    pub carriers: &'a Carriers,
    pub account: &'a Account,
    pub tenant: Uuid,
    pub shipment: Uuid,
    pub claim: DateTime<Utc>,
    pub parcel: Option<String>,
    pub asked_for_label: bool,
    pub maybe_bought: bool,
    pub cash: i64,
}

impl Run<'_> {
    pub async fn print(&mut self, method: Carrier, req: &ShipmentRequest) -> Result<Label, Error> {
        match self.prepare_and_print(method, req).await {
            Err(Error::Conflict {
                code: "label_already_made",
                ..
            }) => self.withdraw("label_lost_at_carrier").await?,
            Err(Error::Conflict {
                code: "parcel_gone",
                ..
            }) => self.store(None).await?,
            done => return done,
        }
        self.prepare_and_print(method, req).await
    }

    async fn prepare_and_print(
        &mut self,
        method: Carrier,
        req: &ShipmentRequest,
    ) -> Result<Label, Error> {
        if self.parcel.is_none() {
            self.carriers.refuse_closed(self.account, req).await?;
            let mark = self.account.carrier.mark_before_sending(req);
            if !self.still_ours_with(mark.as_deref()).await? {
                return Err(self.withdraw_if_cancelled().await);
            }
            self.parcel = mark;
            match self.carriers.announce(self.account, method, req).await {
                Ok(new) => self.store(Some(new.carrier_ref)).await?,
                Err(e) if self.parcel.is_some() && e.code() != MAYBE_SENT => {
                    self.store(None).await?;
                    return Err(e);
                }
                Err(e) => return Err(e),
            }
        }
        let parcel = self.parcel.clone().unwrap_or_default();
        match self.carriers.settle(self.account, &parcel, req).await? {
            Settled::Final => {}
            Settled::Parcel(number) => self.store(Some(number)).await?,
            Settled::Refused(e) => {
                self.store(None).await?;
                return Err(e);
            }
        }
        let announced = Announced {
            carrier_ref: self.parcel.clone().unwrap_or_default(),
            tracking_number: None,
            tracking_url: None,
        };
        self.renew().await?;
        self.asked_for_label = true;
        self.carriers
            .label(self.account, &announced, &mut self.maybe_bought)
            .await
    }

    pub async fn withdraw(&mut self, refused: &'static str) -> Result<(), Error> {
        let parcel = self.parcel.clone().unwrap_or_default();
        let shown = self.account.carrier.shown_to_staff(&parcel);
        self.renew().await?;
        match self.carriers.take_back_unsold(self.account, &parcel).await {
            Ok(TakenBack::Yes) => self.store(None).await,
            Ok(TakenBack::AlreadySold) => Ok(()),
            Err(e @ Error::Unavailable(_)) => Err(e),
            Err(e) if e.code() == MAYBE_BOUGHT => {
                self.maybe_bought = true;
                Err(e)
            }
            Err(_) => Err(Error::ConflictOn {
                code: refused,
                field: shown.to_owned(),
                detail: format!(
                    "the carrier did not take parcel {shown} back: do not use its label, cancel \
                     it here and create a new one"
                ),
            }),
        }
    }

    async fn renew(&mut self) -> Result<(), Error> {
        self.store(self.parcel.clone()).await
    }

    async fn store(&mut self, parcel: Option<String>) -> Result<(), Error> {
        let ours = self.still_ours_with(parcel.as_deref()).await?;
        self.parcel = parcel;
        if ours {
            Ok(())
        } else {
            Err(self.withdraw_if_cancelled().await)
        }
    }

    async fn still_ours_with(&mut self, parcel: Option<&str>) -> Result<bool, Error> {
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let renewed = sqlx::query_scalar!(
            "UPDATE shipments SET carrier_ref = $3, updated_at = clock_timestamp(),
                 cod_minor = CASE WHEN $3::text IS NULL THEN $4 ELSE cod_minor END
             WHERE id = $1 AND status = 'creating' AND updated_at = $2
             RETURNING updated_at",
            self.shipment,
            self.claim,
            parcel,
            self.cash
        )
        .fetch_optional(&mut *tx)
        .await?;
        tx.commit().await?;
        if let Some(claim) = renewed {
            self.claim = claim;
        }
        Ok(renewed.is_some())
    }

    pub async fn withdraw_if_cancelled(&self) -> Error {
        let cancelled = async {
            let mut tx = tenant_tx(self.db, self.tenant).await?;
            let status =
                sqlx::query_scalar!("SELECT status FROM shipments WHERE id = $1", self.shipment)
                    .fetch_one(&mut *tx)
                    .await?;
            Ok::<_, Error>(status == "cancelled")
        };
        match cancelled.await {
            Ok(true) => {}
            Ok(false) => return in_progress(),
            Err(e) => return e,
        }
        let counts = self.asked_for_label || !self.account.carrier.forgets_an_unprinted_parcel();
        if let Some(parcel) = self.parcel.as_ref().filter(|_| counts) {
            let deleted = self.carriers.delete(self.account, parcel).await;
            let (db, tenant, shipment) = (self.db, self.tenant, self.shipment);
            if let Err(e) =
                withdrawn(db, tenant, self.account.carrier, shipment, parcel, deleted).await
            {
                return e;
            }
        }
        Error::Conflict {
            code: "label_cancelled",
            detail: "the shipment was cancelled while the label was being created".into(),
        }
    }

    pub async fn failed(&self, e: Error) -> Result<Error, Error> {
        let text = match &e {
            _ if self.maybe_bought => MAYBE_BOUGHT.to_owned(),
            Error::Validation {
                code: "carrier_rejected",
                detail,
            } if self.parcel.is_none() => detail.chars().take(200).collect(),
            Error::Validation {
                code: "carrier_rejected",
                ..
            } => NOT_LOADED.to_owned(),
            Error::Validation { code, .. } | Error::ConflictOn { code, .. } => (*code).to_owned(),
            Error::Field { code, field, .. } => format!("{code}:{field}"),
            _ => NOT_LOADED.to_owned(),
        };
        let refused =
            self.parcel.is_none() && matches!(e, Error::Validation { .. } | Error::Field { .. });
        let mut tx = tenant_tx(self.db, self.tenant).await?;
        let kept = sqlx::query!(
            "UPDATE shipments SET carrier_status = $3,
                 status = CASE WHEN $4 THEN 'cancelled' ELSE status END, updated_at = now()
             WHERE id = $1 AND status = 'creating' AND updated_at = $2",
            self.shipment,
            self.claim,
            text,
            refused
        )
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0;
        tx.commit().await?;
        let not_loaded = matches!(e, Error::Unavailable(_) | Error::Storage(_));
        if !kept && (not_loaded || e.code() == MAYBE_BOUGHT) {
            return Ok(self.withdraw_if_cancelled().await);
        }
        if !not_loaded {
            return Ok(e);
        }
        tracing::error!(shipment = %self.shipment, error = %e, "label not loaded");
        Ok(Error::Conflict {
            code: NOT_LOADED,
            detail: "the label could not be loaded: create it again".into(),
        })
    }
}
