//! PPL CPL API ("MyAPI2", base `https://api.dhl.com/ecs/ppl/myapi2`):
//!
//! - OAuth 2 client credentials: `POST /login/getAccessToken` (`scope=myapi2`); tokens live
//!   30 minutes and are reused (PPL asks not to request one per call).
//! - `POST /shipment/batch` → `201` + `Location: /shipment/batch/{batchId}`; `GET` that until
//!   the item's `importState` is `Complete` with a `labelUrl` (a PDF, fetched with the token).
//!   Products: `PRIV` (B2C), `PRID` (B2C with cash on delivery: `cashOnDelivery`).
//! - Tracking: `GET /shipment?ShipmentNumbers=…` → `trackAndTrace.phase` (`Order`,
//!   `InTransport`, `Delivering`, `PickupPoint`, `Delivered`, `Returning`, `BackToSender`,
//!   `Canceled`).

use chrono::{Duration, Utc};
use platform::Error;
use serde::Deserialize;
use serde_json::json;

use super::{
    Announced, Carriers, Field, FieldKind, Label, MAX_LABEL_BYTES, Module, SENDER_LABEL, Settings,
    ShipmentRequest, TIMEOUT, Tracked,
};
use crate::money::Currency;
use crate::shipping::Carrier;

const NAME: &str = "PPL";
const CLIENT_ID: &str = "client_id";
const CLIENT_SECRET: &str = "client_secret";

pub(crate) const MODULE: Module = Module {
    key: "ppl",
    services: &[Carrier::Ppl],
    countries: &["CZ"],
    currencies: &[Currency::Czk],
    fields: &[
        Field {
            key: CLIENT_ID,
            kind: FieldKind::Text,
            secret: true,
            required: true,
            min_length: 3,
            max_length: 100,
        },
        Field {
            key: CLIENT_SECRET,
            kind: FieldKind::Password,
            secret: true,
            required: true,
            min_length: 8,
            max_length: 500,
        },
        SENDER_LABEL,
    ],
    test_mode: false,
    accept: |s| {
        let id = s.get(CLIENT_ID);
        if id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        {
            Ok(())
        } else {
            Err("client_id: letters, digits, - and _")
        }
    },
    public_key: |_| None,
};
/// Batch processing is asynchronous at PPL; poll this often, 1 s apart.
const BATCH_POLLS: u32 = 10;

#[derive(Deserialize)]
struct Token {
    access_token: String,
    expires_in: Option<i64>,
}

async fn token(c: &Carriers, s: &Settings) -> Result<String, Error> {
    match c.cached_ppl_token(s.get(CLIENT_ID), s.get(CLIENT_SECRET)) {
        Some(t) => Ok(t),
        None => new_token(c, s).await,
    }
}

/// A new token, never the cached one: PPL may have closed the account since.
pub(crate) async fn check(c: &Carriers, s: &Settings) -> Result<(), Error> {
    new_token(c, s).await.map(|_| ())
}

async fn new_token(c: &Carriers, s: &Settings) -> Result<String, Error> {
    let (id, secret) = (s.get(CLIENT_ID), s.get(CLIENT_SECRET));
    let res = c
        .http
        .post(format!("{}/login/getAccessToken", c.ppl_url))
        .form(&[
            ("grant_type", "client_credentials"),
            ("client_id", id),
            ("client_secret", secret),
            ("scope", "myapi2"),
        ])
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| super::unavailable(NAME, e))?;
    if matches!(res.status().as_u16(), 400 | 401 | 403) {
        return Err(super::rejected(NAME, "the client credentials were refused"));
    }
    if !res.status().is_success() {
        return Err(super::unavailable(NAME, format!("HTTP {}", res.status())));
    }
    let t: Token = serde_json::from_slice(&super::read_capped(NAME, res, 64 * 1024).await?)
        .map_err(|e| super::unavailable(NAME, e))?;
    let ttl = t.expires_in.unwrap_or(1800).clamp(60, 3600) - 60;
    c.store_ppl_token(
        id,
        secret,
        t.access_token.clone(),
        Utc::now() + Duration::seconds(ttl),
    );
    Ok(t.access_token)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BatchItem {
    shipment_number: Option<String>,
    import_state: Option<String>,
    label_url: Option<String>,
    error_message: Option<String>,
}

#[derive(Deserialize)]
struct Batch {
    #[serde(default)]
    items: Vec<BatchItem>,
}

/// Only URLs on the configured API origin are followed (the label URL comes from PPL).
fn same_origin(base: &str, url: &str) -> bool {
    match (reqwest::Url::parse(base), reqwest::Url::parse(url)) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => false,
    }
}

/// Phase 1: submits the batch; its location is the reference until the label phase.
pub(crate) async fn announce(
    c: &Carriers,
    s: &Settings,
    _: Carrier,
    req: &ShipmentRequest,
) -> Result<Announced, Error> {
    let bearer = token(c, s).await?;
    let mut shipment = json!({
        "referenceId": req.reference,
        "productType": if req.cod_minor.is_some() { "PRID" } else { "PRIV" },
        "recipient": {
            "name": req.recipient_name,
            "street": req.street,
            "city": req.city,
            "zipCode": req.postal_code.replace(' ', ""),
            "country": req.country,
            "email": req.email,
            "phone": req.phone,
        },
        "shipmentSet": { "numberOfShipments": 1 },
    });
    // Optional contact fields are left out rather than sent as null.
    if let Some(r) = shipment["recipient"].as_object_mut() {
        r.retain(|_, v| !v.is_null());
    }
    if let Some(cod) = req.cod_minor {
        shipment["cashOnDelivery"] = json!({
            "codCurrency": req.currency,
            "codPrice": cod as f64 / 100.0,
            "codVarSym": req.reference,
        });
    }
    let body = json!({
        "returnChannel": { "type": "None" },
        "labelSettings": {
            "format": "Pdf",
            "dpi": 300,
            "completeLabelSettings": { "isCompleteLabelRequested": false },
        },
        "shipments": [shipment],
    });
    let res = c
        .http
        .post(format!("{}/shipment/batch", c.ppl_url))
        .bearer_auth(&bearer)
        .json(&body)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| super::unavailable(NAME, e))?;
    if res.status().as_u16() == 400 {
        let detail = super::read_capped(NAME, res, 64 * 1024).await?;
        return Err(super::rejected(NAME, String::from_utf8_lossy(&detail)));
    }
    if res.status().as_u16() != 201 {
        return Err(super::unavailable(NAME, format!("HTTP {}", res.status())));
    }
    let location = res
        .headers()
        .get("location")
        .and_then(|v| v.to_str().ok())
        .filter(|l| batch_path(l))
        .ok_or_else(|| super::unavailable(NAME, "no batch location"))?
        .to_owned();
    Ok(Announced {
        carrier_ref: format!("{BATCH}{location}"),
        tracking_number: None,
        tracking_url: None,
    })
}

/// A batch reference as stored until the shipment number is known.
const BATCH: &str = "batch:";

fn batch_path(l: &str) -> bool {
    l.starts_with("/shipment/batch/")
        && !l.contains("..")
        && l[16..]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn tracking_url(number: &str) -> String {
    format!("https://www.ppl.cz/vyhledat-zasilku?shipmentId={number}")
}

/// Phase 2: waits for the batch to be processed, then downloads the label (with the token,
/// only from the API's own origin; no redirects are followed).
pub(crate) async fn label(
    c: &Carriers,
    s: &Settings,
    announced: &Announced,
) -> Result<Label, Error> {
    let location = announced
        .carrier_ref
        .strip_prefix(BATCH)
        .filter(|l| batch_path(l))
        .ok_or_else(|| super::unavailable(NAME, "not a batch reference"))?;
    let bearer = token(c, s).await?;
    let mut item = None;
    for attempt in 0..BATCH_POLLS {
        if attempt > 0 {
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
        let res = c
            .http
            .get(format!("{}{location}", c.ppl_url))
            .bearer_auth(&bearer)
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|e| super::unavailable(NAME, e))?
            .error_for_status()
            .map_err(|e| super::unavailable(NAME, e))?;
        let batch: Batch =
            serde_json::from_slice(&super::read_capped(NAME, res, 256 * 1024).await?)
                .map_err(|e| super::unavailable(NAME, e))?;
        if let Some(i) = batch.items.into_iter().next() {
            if let Some(msg) = i.error_message.clone().filter(|m| !m.is_empty()) {
                return Err(super::rejected(NAME, msg));
            }
            if i.import_state.as_deref() == Some("Complete") && i.label_url.is_some() {
                item = Some(i);
                break;
            }
        }
    }
    let item = item.ok_or_else(|| super::unavailable(NAME, "the batch is still processing"))?;
    let number = item
        .shipment_number
        .ok_or_else(|| super::unavailable(NAME, "no shipment number"))?;
    let label_url = item.label_url.unwrap_or_default();
    if !same_origin(&c.ppl_url, &label_url) {
        return Err(super::unavailable(NAME, "label URL outside the API"));
    }
    let res = c
        .http
        .get(&label_url)
        .bearer_auth(&bearer)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| super::unavailable(NAME, e))?
        .error_for_status()
        .map_err(|e| super::unavailable(NAME, e))?;
    let pdf = super::read_capped(NAME, res, MAX_LABEL_BYTES).await?;
    if !pdf.starts_with(b"%PDF") {
        return Err(super::unavailable(NAME, "label is not a PDF"));
    }
    Ok(Label {
        tracking_url: tracking_url(&number),
        carrier_ref: number.clone(),
        tracking_number: number,
        pdf,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrackAndTrace {
    phase: Option<String>,
    last_event_code: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShipmentInfo {
    shipment_number: String,
    track_and_trace: Option<TrackAndTrace>,
}

pub(crate) fn map_phase(phase: &str) -> Tracked {
    match phase {
        "Order" => Tracked::Announced,
        "Delivered" => Tracked::Delivered,
        "Returning" | "BackToSender" => Tracked::Returned,
        "Canceled" => Tracked::Cancelled,
        _ => Tracked::InTransit,
    }
}

pub(crate) async fn track(
    c: &Carriers,
    s: &Settings,
    number: &str,
) -> Result<(Tracked, String), Error> {
    let bearer = token(c, s).await?;
    let res = c
        .http
        .get(
            reqwest::Url::parse_with_params(
                &format!("{}/shipment", c.ppl_url),
                &[("ShipmentNumbers", number)],
            )
            .map_err(|e| super::unavailable(NAME, e))?,
        )
        .bearer_auth(&bearer)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| super::unavailable(NAME, e))?
        .error_for_status()
        .map_err(|e| super::unavailable(NAME, e))?;
    let list: Vec<ShipmentInfo> =
        serde_json::from_slice(&super::read_capped(NAME, res, 256 * 1024).await?)
            .map_err(|e| super::unavailable(NAME, e))?;
    let t = list
        .into_iter()
        .find(|s| s.shipment_number == number)
        .and_then(|s| s.track_and_trace)
        .ok_or_else(|| super::unavailable(NAME, "unknown shipment"))?;
    let phase = t.phase.unwrap_or_else(|| "Order".into());
    Ok((
        map_phase(&phase),
        format!("{phase} {}", t.last_event_code.unwrap_or_default())
            .trim()
            .to_owned(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_and_origins() {
        assert_eq!(map_phase("Order"), Tracked::Announced);
        assert_eq!(map_phase("InTransport"), Tracked::InTransit);
        assert_eq!(map_phase("Delivered"), Tracked::Delivered);
        assert_eq!(map_phase("BackToSender"), Tracked::Returned);
        assert_eq!(map_phase("Canceled"), Tracked::Cancelled);
        assert!(same_origin(
            "http://mocks:4010/ppl",
            "http://mocks:4010/ppl/shipment/batch/x/label"
        ));
        assert!(!same_origin(
            "https://api.dhl.com/ecs/ppl/myapi2",
            "https://evil.example/label"
        ));
    }
}
