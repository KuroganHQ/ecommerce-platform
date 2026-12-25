//! MyGLS API (ver. 25.12.11., https://api.mygls.hu/docs/MyGLS_API.pdf).
//!
//! `GetPrintedLabels` asked again may answer error 18, so a label may be printed once only.

use platform::Error;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha512};

use super::{
    Announced, Carriers, Field, FieldKind, Label, MAX_LABEL_BYTES, Module, SENDER_LABEL, Settings,
    ShipmentRequest, TIMEOUT, Tracked,
};
use crate::money::Currency;
use crate::shipping::Carrier;

const NAME: &str = "GLS";
const COUNTRY: &str = "country";
const CLIENT_NUMBER: &str = "client_number";
const USERNAME: &str = "username";
const PASSWORD: &str = "password";
const COUNTRIES: &[&str] = &["CZ", "SK", "HU"];

const fn field(key: &'static str, kind: FieldKind, min_length: usize, max_length: usize) -> Field {
    Field {
        key,
        kind,
        secret: false,
        required: true,
        min_length,
        max_length,
    }
}

pub(crate) const MODULE: Module = Module {
    key: "gls",
    services: &[Carrier::GlsAddress],
    countries: COUNTRIES,
    currencies: &[Currency::Czk, Currency::Eur, Currency::Huf],
    fields: &[
        field(COUNTRY, FieldKind::Country, 2, 2),
        field(CLIENT_NUMBER, FieldKind::Text, 1, 9),
        field(USERNAME, FieldKind::Text, 3, 200),
        Field {
            secret: true,
            ..field(PASSWORD, FieldKind::Password, 1, 200)
        },
        SENDER_LABEL,
    ],
    test_mode: false,
    normalize: |s| {
        let country = s.get(COUNTRY).to_ascii_uppercase();
        if !COUNTRIES.contains(&country.as_str()) {
            return Err(super::refused(COUNTRY, "CZ, SK or HU"));
        }
        s.set(COUNTRY, country);
        if !s.get(CLIENT_NUMBER).bytes().all(|b| b.is_ascii_digit()) {
            return Err(super::refused(CLIENT_NUMBER, "digits only"));
        }
        Ok(())
    },
    public_key: |_| None,
};

#[derive(Deserialize)]
struct ErrorInfo {
    #[serde(rename = "ErrorCode")]
    code: i64,
}

type Errors = Option<Vec<ErrorInfo>>;

fn refusal(errors: Errors) -> Option<Error> {
    let code = errors?.first()?.code;
    tracing::warn!(code, "GLS refused a request");
    Some(match code {
        4 => Error::Conflict {
            code: "parcel_gone",
            detail: "GLS does not know this parcel any more".into(),
        },
        18 => Error::Conflict {
            code: "label_already_made",
            detail: "GLS made this label before".into(),
        },
        1000 | 1001 => super::unavailable(NAME, format!("error {code}")),
        _ => super::rejected(NAME, format!("error {code}")),
    })
}

async fn post<T: DeserializeOwned>(
    c: &Carriers,
    s: &Settings,
    method: &str,
    mut body: Value,
    max: usize,
) -> Result<T, Error> {
    body["Username"] = json!(s.get(USERNAME));
    body["Password"] = json!(Sha512::digest(s.get(PASSWORD).as_bytes()).as_slice());
    let host = c
        .gls_url
        .replace("COUNTRY", &s.get(COUNTRY).to_ascii_lowercase());
    let res = c
        .http
        .post(format!("{}/{method}", host.trim_end_matches('/')))
        .json(&body)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| super::unavailable(NAME, e.without_url()))?;
    if res.status().as_u16() == 401 {
        return Err(super::rejected(NAME, "the login was refused"));
    }
    if !res.status().is_success() {
        return Err(super::unavailable(NAME, format!("HTTP {}", res.status())));
    }
    serde_json::from_slice(&super::read_capped(NAME, res, max).await?)
        .map_err(|_| super::unavailable(NAME, "unexpected response"))
}

#[derive(Deserialize)]
struct Points {
    #[serde(rename = "ErrorCode", default)]
    code: i64,
}

/// Asks for the delivery points that changed since now: it needs the login, changes nothing and
/// answers next to nothing.
pub(crate) async fn check(c: &Carriers, s: &Settings) -> Result<(), Error> {
    let body = json!({
        "CountryIsoCode": s.get(COUNTRY),
        "LastUpdateTime": format!("/Date({})/", chrono::Utc::now().timestamp_millis()),
    });
    let method = "MasterDataService.svc/json/GetDeliveryPoints";
    let answer: Points = post(c, s, method, body, 32 * 1024 * 1024).await?;
    match answer.code {
        0 => Ok(()),
        code => Err(refusal(Some(vec![ErrorInfo { code }]))
            .unwrap_or_else(|| super::unavailable(NAME, "unexpected response"))),
    }
}

/// GLS takes digits only as the house number.
fn house_number(line: &str) -> (&str, &str, &str) {
    let line = line.trim();
    let Some((street, last)) = line.rsplit_once(char::is_whitespace) else {
        return (line, "", "");
    };
    let digits = last.bytes().take_while(u8::is_ascii_digit).count();
    if last[..digits].bytes().all(|b| b == b'0') {
        return (line, "", "");
    }
    (street.trim_end(), &last[..digits], &last[digits..])
}

fn address(
    name: &str,
    contact: &str,
    [street, city, zip, country]: [&str; 4],
    phone: &str,
    email: &str,
) -> Value {
    let (street, number, info) = house_number(street);
    json!({
        "Name": name,
        "ContactName": contact,
        "Street": street,
        "HouseNumber": number,
        "HouseNumberInfo": info,
        "City": city,
        "ZipCode": zip,
        "CountryIsoCode": country,
        "ContactPhone": phone,
        "ContactEmail": email,
    })
}

#[derive(Deserialize)]
struct Prepared {
    #[serde(rename = "ParcelInfoList", default)]
    parcels: Option<Vec<ParcelInfo>>,
    #[serde(rename = "PrepareLabelsError", default)]
    errors: Errors,
}

#[derive(Deserialize)]
struct ParcelInfo {
    #[serde(rename = "ParcelId")]
    id: i64,
}

pub(crate) fn reference(req: &ShipmentRequest) -> String {
    let id = req.shipment_id.simple().to_string();
    format!("{}-{}", req.reference, &id[id.len() - 8..])
}

pub(crate) async fn announce(
    c: &Carriers,
    s: &Settings,
    req: &ShipmentRequest,
) -> Result<Announced, Error> {
    if !COUNTRIES.contains(&req.country.as_str()) {
        let detail = format!("no delivery to {}", req.country);
        return Err(super::rejected(NAME, detail));
    }
    if req.cod_minor.is_some() {
        return Err(super::rejected(NAME, "no cash on delivery yet"));
    }
    let from = &req.sender;
    if [&from.street, &from.city, &from.postal_code, &from.country]
        .into_iter()
        .any(|v| v.trim().is_empty())
    {
        return Err(Error::Validation {
            code: "sender_address_missing",
            detail: "GLS needs the address of your company: fill it in first".into(),
        });
    }
    let client: i64 = s
        .get(CLIENT_NUMBER)
        .parse()
        .map_err(|_| Error::Internal("stored GLS client number".into()))?;
    let sender = s.get(SENDER_LABEL.key);
    let name = req.company.as_deref().unwrap_or(&req.recipient_name);
    let body = json!({
        "WebshopEngine": "EU Commerce Platform",
        "ParcelList": [{
            "ClientNumber": client,
            "ClientReference": reference(req),
            "Count": 1,
            "Content": req.reference,
            "PickupAddress": address(sender, sender,
                [&from.street, &from.city, &from.postal_code, &from.country],
                &from.phone, &from.email),
            "DeliveryAddress": address(name, &req.recipient_name,
                [&req.street, &req.city, &req.postal_code, &req.country],
                req.phone.as_deref().unwrap_or_default(), &req.email),
            "ServiceList": [],
        }],
    });
    let method = "ParcelService.svc/json/PrepareLabels";
    let answer: Prepared = post(c, s, method, body, 256 * 1024).await?;
    if let Some(e) = refusal(answer.errors) {
        return Err(e);
    }
    let parcel = answer
        .parcels
        .and_then(|p| p.into_iter().next())
        .ok_or_else(|| super::unavailable(NAME, "no parcel id"))?;
    Ok(Announced {
        carrier_ref: parcel.id.to_string(),
        tracking_number: None,
        tracking_url: None,
    })
}

fn parcel_id(carrier_ref: &str) -> Result<i64, Error> {
    carrier_ref
        .parse()
        .map_err(|_| super::unavailable(NAME, "not a parcel id"))
}

#[derive(Deserialize)]
struct Printed {
    #[serde(rename = "Labels", default)]
    pdf: Option<Vec<u8>>,
    #[serde(rename = "PrintDataInfoList", default)]
    parcels: Option<Vec<PrintedParcel>>,
    #[serde(rename = "GetPrintedLabelsErrorList", default)]
    errors: Errors,
}

#[derive(Deserialize)]
struct PrintedParcel {
    #[serde(rename = "ParcelNumber")]
    number: i64,
}

fn tracking_url(country: &str, number: &str) -> String {
    let page = match country {
        "SK" => "SK/sk/sledovanie-zasielok",
        "HU" => "HU/hu/csomagkovetes",
        _ => "CZ/cs/sledovani-zasilek",
    };
    format!("https://gls-group.com/{page}/?match={number}")
}

pub(crate) async fn label(
    c: &Carriers,
    s: &Settings,
    announced: &Announced,
) -> Result<Label, Error> {
    let id = parcel_id(&announced.carrier_ref)?;
    let body = json!({
        "ParcelIdList": [id],
        "ShowPrintDialog": false,
        "TypeOfPrinter": "Thermo",
    });
    let method = "ParcelService.svc/json/GetPrintedLabels";
    let max = MAX_LABEL_BYTES * "255,".len();
    let answer: Printed = post(c, s, method, body, max).await?;
    if let Some(e) = refusal(answer.errors) {
        return Err(e);
    }
    let pdf = answer.pdf.unwrap_or_default();
    if !pdf.starts_with(b"%PDF") || pdf.len() > MAX_LABEL_BYTES {
        return Err(super::unavailable(NAME, "label is not a PDF"));
    }
    let number = answer
        .parcels
        .and_then(|p| p.into_iter().next())
        .map(|p| p.number.to_string())
        .ok_or_else(|| super::unavailable(NAME, "no parcel number"))?;
    Ok(Label {
        tracking_url: tracking_url(s.get(COUNTRY), &number),
        carrier_ref: announced.carrier_ref.clone(),
        tracking_number: number,
        pdf,
    })
}

#[derive(Deserialize)]
struct Deleted {
    #[serde(rename = "DeleteLabelsErrorList", default)]
    errors: Errors,
}

pub(crate) async fn delete(c: &Carriers, s: &Settings, carrier_ref: &str) -> Result<(), Error> {
    let body = json!({ "ParcelIdList": [parcel_id(carrier_ref)?] });
    let method = "ParcelService.svc/json/DeleteLabels";
    let answer: Deleted = post(c, s, method, body, 256 * 1024).await?;
    match refusal(answer.errors) {
        None
        | Some(Error::Conflict {
            code: "parcel_gone",
            ..
        }) => Ok(()),
        Some(e) => Err(e),
    }
}

pub(crate) async fn track(
    _: &Carriers,
    _: &Settings,
    _carrier_ref: &str,
) -> Result<(Tracked, String), Error> {
    Ok((Tracked::Announced, String::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_the_house_number_off_the_street() {
        for (line, parts) in [
            ("Dlouhá 12/3a", ("Dlouhá", "12", "/3a")),
            ("Nám. 28. října 5", ("Nám. 28. října", "5", "")),
            ("Václavské náměstí", ("Václavské náměstí", "", "")),
            ("Lhota 0", ("Lhota 0", "", "")),
            ("Lhota", ("Lhota", "", "")),
            (" Fő utca  7B ", ("Fő utca", "7", "B")),
        ] {
            assert_eq!(house_number(line), parts, "{line}");
        }
    }
}
