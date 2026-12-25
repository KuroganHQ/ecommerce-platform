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
use crate::pickup_points::Lookup;
use crate::shipping::Carrier;

const NAME: &str = "GLS";
const COUNTRY: &str = "country";
const CLIENT_NUMBER: &str = "client_number";
const USERNAME: &str = "username";
const PASSWORD: &str = "password";
const COUNTRIES: &[&str] = &["CZ", "SK", "HU"];

const fn field(key: &'static str, kind: FieldKind, min_length: usize, max_length: usize) -> Field {
    Field {
        group: None,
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
    services: &[Carrier::GlsAddress, Carrier::GlsPoint],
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
        13 | 23 => told(
            "parcel_address_refused",
            "check the address, phone and e-mail",
        ),
        14 => told("carrier_login_refused", "check the login of the account"),
        27 => told(
            "client_number_refused",
            "check the client number of the account",
        ),
        31 => told("carrier_too_busy", "too many requests, wait five minutes"),
        48 => told(
            "cod_currency_refused",
            "wrong currency of the cash on delivery",
        ),
        1000 | 1001 => super::unavailable(NAME, format!("error {code}")),
        _ => Error::Field {
            code: "carrier_refused",
            detail: "GLS refused the parcel".into(),
            field: code.to_string(),
        },
    })
}

fn told(code: &'static str, detail: &str) -> Error {
    Error::Validation {
        code,
        detail: format!("GLS: {detail}"),
    }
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
        return Err(told(
            "carrier_login_refused",
            "check the login of the account",
        ));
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
        code @ (31 | 1000 | 1001) => Err(super::unavailable(NAME, format!("error {code}"))),
        code => Err(super::rejected(NAME, format!("error {code}"))),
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

pub(crate) fn cash_currency(to: &str) -> &'static str {
    match to {
        "HU" => "HUF",
        "SK" => "EUR",
        _ => "CZK",
    }
}

fn cash(from: &str, to: &str, to_point: bool, sent: &str, minor: i64) -> Result<Value, Error> {
    let currency = cash_currency(to);
    let (max, limit) = match (from, currency) {
        ("HU", "HUF") if !to_point => (200_000_000, "2\u{a0}000\u{a0}000 HUF"),
        (_, "HUF") => (49_999_500, "499\u{a0}995 HUF"),
        (_, "EUR") => (265_550, "2\u{a0}655,50 EUR"),
        _ => (6_000_000, "60\u{a0}000 CZK"),
    };
    if sent != currency {
        let detail = format!("cash on delivery there is in {currency}");
        return Err(told("cod_currency_refused", &detail));
    }
    let minor = match currency {
        "EUR" => minor,
        _ => (minor + 50) / 100 * 100,
    };
    if minor > max {
        return Err(Error::Field {
            code: "cod_over_limit",
            detail: "more than GLS collects in cash".into(),
            field: limit.to_owned(),
        });
    }
    serde_json::from_str(&super::decimal(minor)).map_err(|e| Error::Internal(e.to_string()))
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
    let point = req.pickup_point.as_ref();
    if let (Some(point), Some(points)) = (point, &c.gls_points)
        && points.find(&point.country, &point.id).await == Lookup::Gone
    {
        let which = format!("{}, {}, {}", point.name, point.street, point.city);
        return Err(Error::Field {
            code: "pickup_point_closed",
            detail: "GLS: this pickup point no longer takes parcels".into(),
            field: which.chars().take(150).collect(),
        });
    }
    let to = match point {
        Some(p) => [&p.street, &p.city, &p.zip, &p.country],
        None => [&req.street, &req.city, &req.postal_code, &req.country],
    };
    let services = point.map(|p| json!({"Code": "PSD", "PSDParameter": {"StringValue": p.id}}));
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
    let mut parcel = json!({
            "ClientNumber": client,
            "ClientReference": reference(req),
            "Count": 1,
            "Content": req.reference,
            "PickupAddress": address(sender, sender,
                [&from.street, &from.city, &from.postal_code, &from.country],
                &from.phone, &from.email),
            "DeliveryAddress": address(name, &req.recipient_name,
                to.map(String::as_str),
                req.phone.as_deref().unwrap_or_default(), &req.email),
            "ServiceList": services.as_slice(),
    });
    if let Some(minor) = req.cod_minor {
        parcel["CODAmount"] = cash(
            s.get(COUNTRY),
            &req.country,
            point.is_some(),
            &req.currency,
            minor,
        )?;
        parcel["CODCurrency"] = json!(req.currency);
        parcel["CODReference"] = json!(req.reference);
    }
    let body = json!({ "WebshopEngine": "EU Commerce Platform", "ParcelList": [parcel] });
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

#[derive(Deserialize)]
struct Statuses {
    #[serde(rename = "ParcelStatusList", default)]
    list: Option<Vec<ParcelStatus>>,
    #[serde(rename = "GetParcelStatusErrors", default)]
    errors: Errors,
}

#[derive(Deserialize)]
struct ParcelStatus {
    #[serde(rename = "StatusCode")]
    code: String,
    #[serde(rename = "StatusDate")]
    date: String,
    #[serde(rename = "StatusDescription", default)]
    text: Option<String>,
}

impl ParcelStatus {
    fn at(&self) -> i64 {
        let digits = self.date.trim_start_matches("/Date(");
        let end = digits.find(|c: char| !c.is_ascii_digit());
        digits[..end.unwrap_or(digits.len())].parse().unwrap_or(0)
    }

    fn code(&self) -> &str {
        self.code.trim_start_matches('0')
    }

    fn state(&self) -> Tracked {
        state(self.code())
    }
}

fn state(code: &str) -> Tracked {
    match code {
        "51" | "52" | "83" | "84" | "85" => Tracked::Announced,
        "5" | "58" | "92" | "93" => Tracked::Delivered,
        "23" | "40" => Tracked::Returned,
        "28" | "42" | "75" | "91" => Tracked::Cancelled,
        _ => Tracked::InTransit,
    }
}

pub(crate) async fn track(
    c: &Carriers,
    s: &Settings,
    number: Option<&str>,
) -> Result<(Tracked, String), Error> {
    let body = json!({
        "ParcelNumber": parcel_id(number.unwrap_or_default())?,
        "ReturnPOD": false,
        "LanguageIsoCode": match s.get(COUNTRY) {
            "SK" => "SK",
            "HU" => "HU",
            _ => "CS",
        },
    });
    let method = "ParcelService.svc/json/GetParcelStatuses";
    let answer: Statuses = post(c, s, method, body, 1024 * 1024).await?;
    if let Some(e) = refusal(answer.errors) {
        return Err(super::unavailable(NAME, e));
    }
    let list = answer.list.unwrap_or_default();
    let back = |s: &&ParcelStatus| s.state() == Tracked::Returned;
    let returned = list.iter().filter(back).max_by_key(|s| s.at());
    let Some(last) = returned.or_else(|| list.iter().max_by_key(|s| s.at())) else {
        return Ok((Tracked::Announced, String::new()));
    };
    let text = format!(
        "{} {}",
        last.code(),
        last.text.as_deref().unwrap_or_default()
    );
    Ok((last.state(), text.trim().chars().take(200).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_cash_in_the_money_and_up_to_the_limit_of_each_country() {
        for (from, to, currency, most, sent) in [
            ("CZ", "CZ", "CZK", 6_000_049, 60_000.0),
            ("CZ", "SK", "EUR", 265_550, 2_655.5),
            ("SK", "HU", "HUF", 49_999_549, 499_995.0),
            ("HU", "HU", "HUF", 200_000_049, 2_000_000.0),
        ] {
            let at = |minor| cash(from, to, false, currency, minor);
            assert_eq!(at(most).unwrap().as_f64(), Some(sent), "{from} {to}");
            assert_eq!(at(most + 1).unwrap_err().code(), "cod_over_limit");
            assert_eq!(
                cash(from, to, false, "PLN", 100).unwrap_err().code(),
                "cod_currency_refused"
            );
        }
    }

    #[test]
    fn reads_the_statuses_of_the_document() {
        for (code, is) in [
            ("51", Tracked::Announced),
            ("56", Tracked::InTransit),
            ("58", Tracked::Delivered),
            ("40", Tracked::Returned),
            ("42", Tracked::Cancelled),
            ("401", Tracked::InTransit),
        ] {
            assert_eq!(state(code), is, "{code}");
        }
    }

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
