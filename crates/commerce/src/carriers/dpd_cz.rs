//! DPD Czechia GeoAPI, <https://geoapi.dpd.cz/public-docs/>. DPD Slovakia has another interface.
//!
//! Printing the label commits a parcel at DPD. There is no call to cancel one, and DPD charges it
//! once a courier takes it over.

use base64::Engine;
use platform::Error;
use reqwest::header::HeaderValue;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{
    Announced, Carriers, Field, FieldKind, Label, MAX_LABEL_BYTES, Module, Settings,
    ShipmentRequest, TIMEOUT, Tracked,
};
use crate::money::Currency;
use crate::shipping::Carrier;

const NAME: &str = "DPD";
const API_KEY: &str = "api_key";
const CUSTOMER: &str = "customer_number";
const ADDRESS: &str = "address_id";
const MAX_LINE: usize = 35;

const fn field(key: &'static str, min_length: usize, max_length: usize) -> Field {
    Field {
        key,
        group: None,
        kind: FieldKind::Text,
        secret: false,
        required: true,
        min_length,
        max_length,
    }
}

pub(crate) const MODULE: Module = Module {
    key: "dpd_cz",
    services: &[Carrier::DpdCzAddress],
    countries: &["CZ", "SK"],
    currencies: &[Currency::Czk, Currency::Eur],
    fields: &[
        Field {
            kind: FieldKind::Password,
            secret: true,
            ..field(API_KEY, 1, 500)
        },
        field(CUSTOMER, 11, 12),
        field(ADDRESS, 1, 18),
    ],
    test_mode: false,
    normalize: |s| {
        if !s.get(API_KEY).bytes().all(|b| b.is_ascii_graphic()) {
            return Err(super::refused(API_KEY, "no spaces or accents"));
        }
        if !s.get(CUSTOMER).bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(super::refused(CUSTOMER, "letters and digits only"));
        }
        if !s.get(ADDRESS).bytes().all(|b| b.is_ascii_digit()) {
            return Err(super::refused(ADDRESS, "digits only"));
        }
        Ok(())
    },
    public_key: |_| None,
};

#[derive(Default, Deserialize)]
struct Problem {
    #[serde(default)]
    code: String,
    #[serde(default)]
    description: Value,
}

impl Problem {
    fn path(&self) -> &str {
        self.description[0]["path"].as_str().unwrap_or_default()
    }
}

fn told(code: &'static str, detail: &str) -> Error {
    Error::Validation {
        code,
        detail: format!("{NAME}: {detail}"),
    }
}

fn address_refused() -> Error {
    told("parcel_address_refused", "check the address of the order")
}

fn refusal(problem: &Problem) -> Error {
    if problem.path().contains("receiver") {
        return address_refused();
    }
    Error::Field {
        code: "carrier_refused",
        detail: format!("{NAME} refused the parcel"),
        field: problem.code.chars().take(60).collect(),
    }
}

async fn send(
    c: &Carriers,
    s: &Settings,
    path: &str,
    body: Option<&Value>,
    max: usize,
) -> Result<Result<Vec<u8>, Problem>, Error> {
    let mut key = HeaderValue::from_str(s.get(API_KEY))
        .map_err(|_| Error::Internal("stored DPD key".into()))?;
    key.set_sensitive(true);
    let url = format!("{}/v1/{path}", c.dpd_cz_url);
    let req = match body {
        Some(body) => c.http.post(url).json(body),
        None => c.http.get(url),
    };
    let res = req
        .header("x-api-key", key)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|e| super::unavailable(NAME, e.without_url()))?;
    let status = res.status().as_u16();
    let answer = super::read_capped(NAME, res, max).await?;
    match status {
        200..=299 => Ok(Ok(answer)),
        401 | 403 => Err(told("carrier_login_refused", "the account was refused")),
        408 | 409 | 429 | 500.. => Err(super::unavailable(NAME, format!("HTTP {status}"))),
        _ => {
            let problem: Problem = serde_json::from_slice(&answer).unwrap_or_default();
            let (code, path) = (&problem.code, problem.path());
            tracing::warn!(status, code, path, "DPD refused a request");
            Ok(Err(problem))
        }
    }
}

fn parse<T: DeserializeOwned>(answer: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(answer).map_err(|_| super::unavailable(NAME, "unexpected response"))
}

#[derive(Deserialize)]
struct Me {
    customers: Vec<OwnCustomer>,
}

#[derive(Deserialize)]
struct OwnCustomer {
    customer: Customer,
    addresses: Vec<OwnAddress>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Customer {
    #[serde(rename = "DSW")]
    dsw: String,
    is_active: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OwnAddress {
    it4em_id: i64,
    is_active: bool,
}

/// DPD repeats the key in this answer, so nothing of it goes into an error or a log.
pub(crate) async fn check(c: &Carriers, s: &Settings) -> Result<(), Error> {
    let answer = send(c, s, "me", None, 1024 * 1024)
        .await?
        .map_err(|_| super::rejected(NAME, "the account was refused"))?;
    let address = address_id(s)?;
    let known = parse::<Me>(&answer)?.customers.iter().any(|own| {
        own.customer.is_active
            && own.customer.dsw == s.get(CUSTOMER)
            && own
                .addresses
                .iter()
                .any(|a| a.is_active && a.it4em_id == address)
    });
    known
        .then_some(())
        .ok_or_else(|| super::rejected(NAME, "unknown customer number or address ID"))
}

fn address_id(s: &Settings) -> Result<i64, Error> {
    let id = s.get(ADDRESS).parse();
    id.map_err(|_| Error::Internal("stored DPD address".into()))
}

fn two_lines(text: &str) -> Option<(String, Option<String>)> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let fits = |s: &str| s.chars().count() <= MAX_LINE;
    if fits(&text) {
        return Some((text, None));
    }
    let (first, rest) = text
        .rmatch_indices(' ')
        .map(|(at, _)| text.split_at(at))
        .find(|(first, _)| fits(first))?;
    let rest = rest.trim_start();
    fits(rest).then(|| (first.to_owned(), Some(rest.to_owned())))
}

fn address(req: &ShipmentRequest) -> Option<Value> {
    let line = req.street.trim();
    let (line, house) = match line.rsplit_once(char::is_whitespace) {
        Some((street, house))
            if line.chars().count() > MAX_LINE
                && house.starts_with(|c: char| c.is_ascii_digit()) =>
        {
            (street, Some(house))
        }
        _ => (line, None),
    };
    let (street, more) = two_lines(line)?;
    let postcode: String = req.postal_code.split_whitespace().collect();
    if req.city.chars().count() > MAX_LINE || !(3..=7).contains(&postcode.len()) {
        return None;
    }
    let mut address = json!({
        "street": street,
        "city": req.city,
        "postalCode": postcode,
        "country": { "isoAlpha2": req.country },
    });
    for (key, value) in [("houseNumber", house), ("additionalInfo", more.as_deref())] {
        if let Some(value) = value {
            address[key] = json!(value);
        }
    }
    Some(address)
}

#[derive(Deserialize)]
struct Created {
    parcels: Vec<CreatedParcel>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreatedParcel {
    parcel_numbers: ParcelNumbers,
}

#[derive(Deserialize)]
struct ParcelNumbers {
    main: String,
}

pub(crate) async fn announce(
    c: &Carriers,
    s: &Settings,
    req: &ShipmentRequest,
) -> Result<Announced, Error> {
    if !MODULE.countries.contains(&req.country.as_str()) {
        return Err(super::rejected(NAME, "delivers to Czechia and Slovakia"));
    }
    if req.cod_minor.is_some() {
        return Err(super::rejected(NAME, "cash on delivery is not possible"));
    }
    let name = req.company.as_deref().unwrap_or(&req.recipient_name);
    let (name1, name2) = two_lines(name).ok_or_else(address_refused)?;
    let mut info = json!({
        "name1": name1,
        "contact": { "person": req.recipient_name, "email": req.email },
    });
    if let Some(name2) = name2 {
        info["name2"] = json!(name2);
    }
    if let Some(phone) = req.phone.as_deref().filter(|p| !p.trim().is_empty()) {
        info["contact"]["phone"] = json!(phone);
    }
    let body = json!([{
        "customer": { "dsw": s.get(CUSTOMER) },
        "shipmentType": "Standard",
        "sender": { "it4emId": address_id(s)? },
        "receiver": { "info": info, "address": address(req).ok_or_else(address_refused)? },
        "references": { "ref1": super::gls::reference(req) },
        "parcels": [{
            "weightGrams": req.weight_g,
            "references": { "ref1": req.reference },
        }],
        "services": { "notification": true },
    }]);
    let answer = send(c, s, "shipments", Some(&body), 256 * 1024)
        .await?
        .map_err(|problem| refusal(&problem))?;
    let created: Vec<Created> = parse(&answer)?;
    let number = created
        .into_iter()
        .flat_map(|shipment| shipment.parcels)
        .map(|parcel| parcel.parcel_numbers.main)
        .find(|n| n.len() == 14 && n.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| super::unavailable(NAME, "no parcel number"))?;
    Ok(Announced {
        carrier_ref: number,
        tracking_number: None,
        tracking_url: None,
    })
}

pub(crate) async fn label(
    c: &Carriers,
    s: &Settings,
    announced: &Announced,
) -> Result<Label, Error> {
    let number = &announced.carrier_ref;
    let body = json!({
        "printType": "PDF",
        "printProperties": { "pageSize": "A6", "labelsPerPage": 1 },
    });
    let path = format!("parcels/{number}/labels");
    let answer = send(c, s, &path, Some(&body), MAX_LABEL_BYTES)
        .await?
        .map_err(|problem| refusal(&problem))?;
    Ok(Label {
        carrier_ref: number.clone(),
        tracking_number: number.clone(),
        tracking_url: format!(
            "https://www.dpdgroup.com/cz/mydpd/my-parcels/search?parcelNumber={number}"
        ),
        pdf: pdf(answer)?,
    })
}

/// GeoAPI's document calls the label base64 and gives it the type `application/pdf`.
fn pdf(answer: Vec<u8>) -> Result<Vec<u8>, Error> {
    if answer.starts_with(b"%PDF") {
        return Ok(answer);
    }
    base64::engine::general_purpose::STANDARD
        .decode(answer.trim_ascii())
        .ok()
        .filter(|pdf| pdf.starts_with(b"%PDF"))
        .ok_or_else(|| super::unavailable(NAME, "label is not a PDF"))
}

pub(crate) fn delete() -> Error {
    super::rejected(NAME, "cannot cancel a label")
}

pub(crate) fn track() -> (Tracked, String) {
    (Tracked::Announced, String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn breaks_a_long_line_at_a_word_and_refuses_what_two_lines_do_not_hold() {
        let two = |a: &str, b: &str| Some((a.to_owned(), Some(b.to_owned())));
        let line = "Dlouhý název společnosti s ručením omezeným";
        assert_eq!(
            two_lines(line),
            two("Dlouhý název společnosti s ručením", "omezeným")
        );
        assert_eq!(two_lines(" Jana  Nová "), Some(("Jana Nová".into(), None)));
        assert_eq!(two_lines(&"x".repeat(36)), None);
        assert_eq!(two_lines(&"slovo ".repeat(13)), None);
    }

    #[test]
    fn takes_the_label_as_a_pdf_or_as_base64() {
        assert_eq!(pdf(b"%PDF-1.4".to_vec()).unwrap(), b"%PDF-1.4");
        assert_eq!(pdf(b"JVBERi0xLjQ=\n".to_vec()).unwrap(), b"%PDF-1.4");
        assert!(pdf(b"{\"code\":\"x\"}".to_vec()).is_err());
    }
}
