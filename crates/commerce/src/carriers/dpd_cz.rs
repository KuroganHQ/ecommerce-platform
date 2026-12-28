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
use crate::shipping::{Carrier, PointList};

const NAME: &str = "DPD";
const API_KEY: &str = "api_key";
const CUSTOMER: &str = "customer_number";
const ADDRESS: &str = "address_id";
/// DPD cuts a longer line of the recipient on its PDF label.
const PRINTED: usize = 31;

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
    services: &[Carrier::DpdCzAddress, Carrier::DpdCzPoint],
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

fn limit(code: &'static str, detail: &str, limit: &str) -> Error {
    Error::Field {
        code,
        detail: format!("{NAME}: {detail}"),
        field: limit.to_owned(),
    }
}

fn name_refused() -> Error {
    told("dpd_name_refused", "the name of the recipient was refused")
}

fn street_refused() -> Error {
    told("dpd_street_refused", "the street was refused")
}

fn city_refused() -> Error {
    told("dpd_city_refused", "the town was refused")
}

fn postcode_refused() -> Error {
    told("dpd_postcode_refused", "the postcode was refused")
}

fn refusal(problem: &Problem) -> Error {
    match problem.path().rsplit(" -> ").next().unwrap_or_default() {
        _ if !problem.path().contains("receiver") => carrier_refused(problem.code.clone()),
        "name1" | "name2" => name_refused(),
        "street" | "houseNumber" | "additionalInfo" => street_refused(),
        "city" => city_refused(),
        "postalCode" => postcode_refused(),
        _ => told("dpd_recipient_refused", "the recipient was refused"),
    }
}

fn carrier_refused(why: String) -> Error {
    Error::Field {
        code: "carrier_refused",
        detail: format!("{NAME} refused the parcel"),
        field: why,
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
    let url = format!("{}/{path}", c.dpd_cz_url);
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
            let mut problem: Problem = serde_json::from_slice(&answer).unwrap_or_default();
            if problem.code.is_empty() {
                problem.code = status.to_string();
            }
            problem.code.truncate(problem.code.floor_char_boundary(60));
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
    let answer = send(c, s, "v1/me", None, 1024 * 1024)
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

fn fits(line: &str) -> bool {
    line.chars().count() <= PRINTED
}

fn two_lines(words: &[&str]) -> Option<(String, Option<String>)> {
    let (first, rest) = (1..=words.len())
        .rev()
        .map(|n| (words[..n].join(" "), words[n..].join(" ")))
        .find(|(first, _)| fits(first))?;
    fits(&rest).then(|| (first, Some(rest).filter(|rest| !rest.is_empty())))
}

/// The street and what stands after its first comma. A line DPD prints whole goes as it is.
fn street_lines(line: &str) -> Option<(String, Option<String>)> {
    let tidy = |line: &str| line.split_whitespace().collect::<Vec<_>>().join(" ");
    let line = tidy(line);
    if fits(&line) {
        return Some((line, None));
    }
    let (street, detail) = line.split_once(',')?;
    let (street, detail) = (tidy(street), tidy(detail));
    (!street.is_empty() && fits(&street) && fits(&detail))
        .then(|| (street, Some(detail).filter(|detail| !detail.is_empty())))
}

fn address(req: &ShipmentRequest) -> Result<Value, Error> {
    let (street, detail) = street_lines(&req.street).ok_or_else(street_refused)?;
    let city = req.city.trim();
    if !fits(city) {
        return Err(city_refused());
    }
    let postcode: String = req.postal_code.split_whitespace().collect();
    if !(3..=7).contains(&postcode.len()) {
        return Err(postcode_refused());
    }
    let mut address = json!({
        "street": street,
        "city": city,
        "postalCode": postcode,
        "country": { "isoAlpha2": req.country },
    });
    if let Some(detail) = detail {
        address["additionalInfo"] = json!(detail);
    }
    Ok(address)
}

pub(crate) fn cash_currency(country: &str) -> &'static str {
    match country {
        "SK" => "EUR",
        _ => "CZK",
    }
}

fn cash(req: &ShipmentRequest, minor: i64) -> Result<Value, Error> {
    let currency = cash_currency(&req.country);
    if req.currency != currency {
        let detail = format!("cash on delivery there is in {currency}");
        return Err(told("cod_currency_refused", &detail));
    }
    let (amount, max, words) = match currency {
        "EUR" if req.pickup_point.is_some() => (minor, 100_000, "1\u{a0}000 EUR"),
        "EUR" => (minor, 250_000, "2\u{a0}500 EUR"),
        _ => ((minor + 50) / 100 * 100, 5_000_000, "50\u{a0}000 CZK"),
    };
    if amount > max {
        let detail = "more than DPD collects in cash";
        return Err(limit("cod_over_limit", detail, words));
    }
    let mut cash = json!({ "amountCents": amount, "currency": currency, "payment": "CashOrCard" });
    if req.reference.len() <= 10 && req.reference.bytes().all(|b| b.is_ascii_digit()) {
        cash["variableSymbol"] = json!(req.reference);
    }
    Ok(cash)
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
    let point = req.pickup_point.as_ref();
    let (max, words) = match point {
        Some(_) => (20_000, "20\u{a0}000 g"),
        None => (31_500, "31\u{a0}500 g"),
    };
    if req.weight_g > max {
        let detail = "too heavy for DPD";
        return Err(limit("parcel_too_heavy", detail, words));
    }
    let name = req.company.as_deref().unwrap_or(&req.recipient_name);
    let words: Vec<_> = name.split_whitespace().collect();
    let (name1, name2) = two_lines(&words).ok_or_else(name_refused)?;
    let mut info = json!({
        "name1": name1,
        "contact": { "person": req.recipient_name, "email": req.email },
    });
    if let Some(name2) = name2 {
        info["name2"] = json!(name2);
    }
    let phone = req.phone.as_deref().map(str::trim);
    if let Some(phone) = phone.filter(|p| !p.is_empty() && fits(p)) {
        info["contact"]["phone"] = json!(phone);
    }
    let mut services = json!({ "notification": true });
    if let Some(point) = point {
        services["pickupPoint"] = json!(point.id);
    }
    if let Some(minor) = req.cod_minor {
        services["cashOnDelivery"] = cash(req, minor)?;
    }
    let body = json!([{
        "customer": { "dsw": s.get(CUSTOMER) },
        "shipmentType": "Standard",
        "sender": { "it4emId": address_id(s)? },
        "receiver": { "info": info, "address": address(req)? },
        "references": { "ref1": super::gls::reference(req) },
        "parcels": [{
            "weightGrams": req.weight_g,
            "references": { "ref1": req.reference },
        }],
        "services": services,
    }]);
    if let Some(point) = point {
        c.refuse_closed(NAME, PointList::DpdCz, point).await?;
    }
    let answer = send(c, s, "v1/shipments", Some(&body), 256 * 1024)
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
    let path = format!("v1/parcels/{number}/labels");
    let answer = send(c, s, &path, Some(&body), MAX_LABEL_BYTES)
        .await?
        .map_err(|problem| carrier_refused(format!("{}, {number}", problem.code)))?;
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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tracking {
    parcel_events: Vec<Event>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    status: Status,
    created_at: String,
    service: Option<Service>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    status_code: String,
    description: String,
}

#[derive(Deserialize)]
struct Service {
    code: String,
}

impl Event {
    /// GeoAPI lists no codes. These stand in DPD Czechia's guide to its older Product API, 2019.
    fn state(&self) -> Option<Tracked> {
        let service = self.service.as_ref().map(|s| s.code.as_str());
        match (self.status.status_code.as_str(), service) {
            (_, Some("298" | "299" | "300" | "301")) => Some(Tracked::Returned),
            ("13", _) => Some(Tracked::Delivered),
            ("02" | "03" | "04" | "05" | "06" | "08" | "09" | "10" | "14" | "18" | "23", _) => {
                Some(Tracked::InTransit)
            }
            _ => None,
        }
    }
}

pub(crate) async fn track(
    c: &Carriers,
    s: &Settings,
    number: &str,
) -> Result<(Tracked, String), Error> {
    let path = format!("v2/parcels/{number}/tracking");
    let answer = send(c, s, &path, None, 1024 * 1024)
        .await?
        .map_err(|problem| refusal(&problem))?;
    let events = parse::<Tracking>(&answer)?.parcel_events;
    for event in events.iter().filter(|e| e.state().is_none()) {
        let code = &event.status.status_code;
        tracing::warn!(code, "DPD reports a status we do not know");
    }
    let has = |state| events.iter().any(|e| e.state() == Some(state));
    let state = [Tracked::Returned, Tracked::Delivered, Tracked::InTransit]
        .into_iter()
        .find(|state| has(*state))
        .unwrap_or(Tracked::Announced);
    let last = events.iter().max_by_key(|e| &e.created_at);
    let words = match state {
        Tracked::Returned => "returned to sender",
        _ => last.map_or("", |e| e.status.description.as_str()),
    };
    Ok((state, words.chars().take(200).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_breaks_at_a_word_into_two_printed_lines() {
        let lines = |name: &str| two_lines(&name.split_whitespace().collect::<Vec<_>>());
        let two = |a: &str, b: &str| Some((a.to_owned(), Some(b.to_owned())));
        assert_eq!(
            lines("Dlouhý název společnosti s ručením omezeným"),
            two("Dlouhý název společnosti s", "ručením omezeným")
        );
        assert_eq!(lines(" Jana  Nová "), Some(("Jana Nová".into(), None)));
        assert_eq!(lines(&"x".repeat(32)), None);
        assert_eq!(lines(&"slovo ".repeat(11)), None);
    }

    #[test]
    fn a_long_street_is_split_only_at_its_first_comma() {
        let sent = |street: &str, detail: Option<&str>| {
            Some((street.to_owned(), detail.map(str::to_owned)))
        };
        for (line, expected) in [
            ("Dlouhá 12, byt 4", sent("Dlouhá 12, byt 4", None)),
            (
                "Námestie 1 mája 16, vchod B, byt 4",
                sent("Námestie 1 mája 16", Some("vchod B, byt 4")),
            ),
            (
                " Náměstí  28. října 1234/56a ,  byt 4, 2. patro",
                sent("Náměstí 28. října 1234/56a", Some("byt 4, 2. patro")),
            ),
            (
                "náměstí Prezidenta Masaryka 1/2,",
                sent("náměstí Prezidenta Masaryka 1/2", None),
            ),
            ("náměstí Prezidenta Masaryka 123/45", None),
            ("Náměstí Československých legionářů 12, byt 4", None),
            ("Dlhá 12, zadný vchod cez dvorček, byt 1234", None),
            (", zadný vchod cez dvorček, byt 12", None),
        ] {
            assert_eq!(street_lines(line), expected, "{line}");
        }
    }

    #[test]
    fn takes_the_label_as_a_pdf_or_as_base64() {
        assert_eq!(pdf(b"%PDF-1.4".to_vec()).unwrap(), b"%PDF-1.4");
        assert_eq!(pdf(b"JVBERi0xLjQ=\n".to_vec()).unwrap(), b"%PDF-1.4");
        assert!(pdf(b"{\"code\":\"x\"}".to_vec()).is_err());
    }
}
