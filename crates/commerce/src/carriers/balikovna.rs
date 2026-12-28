//! Balíkovna, the pickup points of Česká pošta: B2B-ZSKService 1.14.0,
//! <https://www.postaonline.cz/dokumentaceapi/b2b/zsk>.
//!
//! The Post answers a sending with a transaction and says later whether it took the parcel. No call
//! finds a parcel by our reference or takes one back.

use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::Utc;
use hmac::{Hmac, KeyInit, Mac};
use platform::Error;
use reqwest::header::HeaderValue;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{
    Announced, Carriers, Field, FieldKind, Label, MAX_LABEL_BYTES, MAYBE_SENT, Module, Settings,
    Settled, ShipmentRequest, TIMEOUT, Tracked,
};
use crate::invoicing::prague;
use crate::money::Currency;
use crate::shipping::{Carrier, PointList};

/// The authority of the API's certificate is Česká pošta itself, and no common list of authorities
/// has it. From <https://www.postsignum.cz/certifikaty_autorit.html>.
pub(super) const ROOTS: &[u8] = include_bytes!("postsignum_roots.pem");

const NAME: &str = "Balíkovna";
const TOKEN: &str = "api_token";
const SECRET: &str = "secret_key";
const CONTRACT: &str = "contract_id";
const CUSTOMER: &str = "customer_id";
const OFFICE: &str = "post_code";
const LOCATION: &str = "location_number";
const MAX_ANSWER_BYTES: usize = 1024 * 1024;
const MAX_WEIGHT_G: i64 = 15_000;
const MAX_WEIGHT: &str = "15 kg";
const MAX_CROWNS_MINOR: i64 = 5_000_000;
const MAX_CROWNS: &str = "50\u{a0}000 CZK";
/// The Post limits the town to 40 characters, and the name of the point stands there.
const MAX_TOWN: usize = 40;
const DECLARED_VALUE: &str = "7";
const CASH_ON_DELIVERY: &str = "41";
const PATIENCE: Duration = Duration::from_secs(10);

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

const fn secret(key: &'static str) -> Field {
    Field {
        kind: FieldKind::Password,
        secret: true,
        ..field(key, 1, 500)
    }
}

pub(crate) const MODULE: Module = Module {
    key: "balikovna",
    services: &[Carrier::BalikovnaPoint],
    countries: &["CZ"],
    currencies: &[Currency::Czk],
    fields: &[
        secret(TOKEN),
        secret(SECRET),
        field(CONTRACT, 1, 12),
        field(CUSTOMER, 1, 6),
        field(OFFICE, 5, 6),
        field(LOCATION, 1, 9),
    ],
    test_mode: false,
    normalize: |s| {
        for key in [TOKEN, SECRET] {
            if !s.get(key).bytes().all(|b| b.is_ascii_graphic()) {
                return Err(super::refused(key, "no spaces or accents"));
            }
        }
        if !s.get(CUSTOMER).bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(super::refused(CUSTOMER, "letters and digits only"));
        }
        let office: String = s.get(OFFICE).split_whitespace().collect();
        if office.len() != 5 {
            return Err(super::refused(OFFICE, "five digits"));
        }
        s.set(OFFICE, office);
        for key in [CONTRACT, OFFICE, LOCATION] {
            if !s.get(key).bytes().all(|b| b.is_ascii_digit()) {
                return Err(super::refused(key, "digits only"));
            }
        }
        Ok(())
    },
    public_key: |_| None,
};

fn told(code: &'static str, detail: &str) -> Error {
    Error::Validation {
        code,
        detail: format!("{NAME}: {detail}"),
    }
}

fn about(code: &'static str, detail: &str, field: impl Into<String>) -> Error {
    Error::Field {
        code,
        detail: format!("{NAME}: {detail}"),
        field: field.into(),
    }
}

fn carrier_refused(why: String) -> Error {
    about("carrier_refused", "the parcel was refused", why)
}

fn maybe_sent(parcel: &str) -> Error {
    Error::ConflictOn {
        code: MAYBE_SENT,
        detail: format!("{NAME}: Česká pošta may have the parcel, look in Podání Online"),
        field: parcel.to_owned(),
    }
}

enum Failed {
    NothingDone(Error),
    Unknown(Error),
}

impl From<Failed> for Error {
    fn from(failed: Failed) -> Self {
        match failed {
            Failed::NothingDone(e) | Failed::Unknown(e) => e,
        }
    }
}

#[derive(Default, Deserialize)]
struct Problem {
    code: Option<i64>,
}

fn signature(secret: &str, hash: &str, time: i64, nonce: &str) -> Result<String, Error> {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes())
        .map_err(|e| Error::Internal(e.to_string()))?;
    mac.update(format!("{hash};{time};{nonce}").as_bytes());
    Ok(STANDARD.encode(mac.finalize().into_bytes()))
}

/// 202 says that the Post still works on it, any other answer is final.
async fn send(
    c: &Carriers,
    s: &Settings,
    path: &str,
    body: Option<&Value>,
    max: usize,
) -> Result<(bool, Vec<u8>), Failed> {
    let url = format!("{}/{path}", c.balikovna_url);
    let mut req = match body {
        Some(_) => c.balikovna_http.post(url),
        None => c.balikovna_http.get(url),
    };
    let mut hash = String::new();
    if let Some(body) = body {
        let body = body.to_string();
        hash = hex::encode(Sha256::digest(&body));
        req = req
            .header("Content-Type", "application/json;charset=UTF-8")
            .header("Authorization-Content-SHA256", &hash)
            .body(body);
    }
    let time = Utc::now().timestamp();
    let nonce = uuid::Builder::from_random_bytes(rand::random()).into_uuid();
    let signed = signature(s.get(SECRET), &hash, time, &nonce.to_string());
    let signature = signed.map_err(Failed::NothingDone)?;
    let mut token = HeaderValue::from_str(s.get(TOKEN))
        .map_err(|_| Failed::NothingDone(Error::Internal("stored token of the Post".into())))?;
    token.set_sensitive(true);
    let scheme = format!("CP-HMAC-SHA256 nonce=\"{nonce}\", signature=\"{signature}\"");
    let sent = req
        .header("Api-Token", token)
        .header("Authorization-Timestamp", time)
        .header("Authorization", scheme)
        .timeout(TIMEOUT)
        .send()
        .await;
    let res = sent.map_err(|e| {
        let nothing_left = e.is_connect() || e.is_builder();
        let e = super::unavailable(NAME, e.without_url());
        if nothing_left {
            Failed::NothingDone(e)
        } else {
            Failed::Unknown(e)
        }
    })?;
    let status = res.status().as_u16();
    let answer = super::read_capped(NAME, res, max).await;
    let answer = match status {
        200..=299 => return Ok((status != 202, answer.map_err(Failed::Unknown)?)),
        408 | 500.. => {
            let e = super::unavailable(NAME, format!("HTTP {status}"));
            return Err(Failed::Unknown(e));
        }
        _ => answer.unwrap_or_default(),
    };
    Err(Failed::NothingDone(match status {
        401 | 403 => told("carrier_login_refused", "the account was refused"),
        429 => super::unavailable(NAME, "too many requests"),
        _ => {
            let problems: Vec<Problem> = serde_json::from_slice(&answer).unwrap_or_default();
            let code = problems.first().and_then(|p| p.code);
            tracing::warn!(status, code, "Česká pošta refused a request");
            carrier_refused(code.unwrap_or(i64::from(status)).to_string())
        }
    }))
}

fn parse<T: DeserializeOwned>(answer: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(answer).map_err(|_| super::unavailable(NAME, "unexpected response"))
}

fn for_contract(s: &Settings, call: &str) -> String {
    format!("{call}?idContract={}", s.get(CONTRACT))
}

fn location(s: &Settings) -> Result<i64, Error> {
    let number = s.get(LOCATION).parse();
    number.map_err(|_| Error::Internal("stored posting place".into()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    location_number: i64,
}

/// The technological number and the posting office take part in no call that changes nothing.
pub(crate) async fn check(c: &Carriers, s: &Settings) -> Result<(), Error> {
    let path = format!("location/idContract/{}", s.get(CONTRACT));
    let answer = send(c, s, &path, None, MAX_ANSWER_BYTES).await;
    let (_, answer) = answer.map_err(|failed| match failed.into() {
        e @ Error::Unavailable(_) => e,
        _ => super::rejected(NAME, "the account was refused"),
    })?;
    let ours = location(s)?;
    let mut known = parse::<Vec<Location>>(&answer)?.into_iter();
    known
        .any(|l| l.location_number == ours)
        .then_some(())
        .ok_or_else(|| super::rejected(NAME, "unknown posting place"))
}

fn crowns(minor: i64) -> Result<Value, Error> {
    serde_json::from_str(&super::decimal(minor)).map_err(|e| Error::Internal(e.to_string()))
}

fn sending(s: &Settings, req: &ShipmentRequest) -> Result<Value, Error> {
    let point = req.pickup_point.as_ref().filter(|p| p.country == "CZ");
    let point = point.ok_or_else(|| super::rejected(NAME, "delivers to points in Czechia"))?;
    if req.weight_g > MAX_WEIGHT_G {
        return Err(about("parcel_too_heavy", "too heavy", MAX_WEIGHT));
    }
    let reference = super::gls::reference(req);
    let mut params = json!({
        "recordID": reference,
        "prefixParcelCode": "NB",
        "weight": format!("{}.{:03}", req.weight_g / 1000, req.weight_g % 1000),
        "note": reference,
        "notePrint": req.reference,
    });
    let mut services = Vec::new();
    let in_crowns = req.currency == Currency::Czk.code();
    if in_crowns {
        if req.value_minor > MAX_CROWNS_MINOR {
            let detail = "worth more than it takes";
            return Err(about("parcel_too_valuable", detail, MAX_CROWNS));
        }
        params["insuredValue"] = crowns(req.value_minor)?;
        params["currency"] = json!(req.currency);
        services.push(DECLARED_VALUE);
    }
    if let Some(minor) = req.cod_minor {
        if !in_crowns {
            let detail = "cash on delivery is in CZK";
            return Err(told("cod_currency_refused", detail));
        }
        params["amount"] = json!((minor + 50) / 100);
        params["vsVoucher"] = json!(req.reference);
        params["vsParcel"] = json!(req.reference);
        services.push(CASH_ON_DELIVERY);
    }
    let name = req.recipient_name.trim();
    let (first, last) = name.split_once(char::is_whitespace).unwrap_or(("", name));
    let mut to = json!({
        "firstName": first,
        "surname": last.trim_start(),
        "subject": if req.company.is_some() { "P" } else { "F" },
        "emailAddress": req.email,
        "address": {
            "street": NAME,
            "city": point.name.chars().take(MAX_TOWN).collect::<String>(),
            "zipCode": point.id,
            "isoCountry": "CZ",
        },
    });
    if let Some(company) = &req.company {
        to["company"] = json!(company);
    }
    if let Some(phone) = req.phone.as_deref().and_then(phone) {
        to["mobilNumber"] = json!(phone);
    }
    Ok(json!({
        "parcelHeader": {
            "transmissionDate": prague::local(Utc::now()).date(),
            "customerID": s.get(CUSTOMER),
            "postCode": s.get(OFFICE),
            "locationNumber": location(s)?,
        },
        "parcelDataList": [{
            "parcelParams": params,
            "parcelServices": services,
            "parcelAddress": to,
        }],
    }))
}

/// The Post needs an e-mail only, so a phone it could refuse stays out.
fn phone(phone: &str) -> Option<String> {
    let phone: String = phone
        .chars()
        .filter(|c| !matches!(c, ' ' | '-' | '(' | ')' | '\u{a0}'))
        .collect();
    let digits = phone.strip_prefix('+').unwrap_or(&phone);
    ((9..=15).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit()))
        .then_some(phone)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Accepted {
    id_transaction: String,
}

pub(crate) async fn announce(
    c: &Carriers,
    s: &Settings,
    req: &ShipmentRequest,
) -> Result<Announced, Error> {
    let body = sending(s, req)?;
    if let Some(point) = &req.pickup_point {
        c.refuse_closed(NAME, PointList::Balikovna, point).await?;
    }
    let reference = super::gls::reference(req);
    let path = for_contract(s, "sendParcels");
    let answer = match send(c, s, &path, Some(&body), MAX_ANSWER_BYTES).await {
        Ok((_, answer)) => answer,
        Err(Failed::NothingDone(e)) => return Err(e),
        Err(Failed::Unknown(e)) => {
            tracing::error!(parcel = reference, error = %e, "no answer to a sent parcel");
            return Err(maybe_sent(&reference));
        }
    };
    let transaction = parse::<Accepted>(&answer).ok().map(|a| a.id_transaction);
    let transaction = transaction.filter(|id| {
        (1..=50).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    });
    let transaction = transaction.ok_or_else(|| maybe_sent(&reference))?;
    Ok(Announced {
        carrier_ref: format!("{reference}{REFERENCE_END}{transaction}"),
        tracking_number: None,
        tracking_url: None,
    })
}

const REFERENCE_END: char = '.';

fn is_number(parcel: &str) -> bool {
    parcel.len() == 13
        && parcel.starts_with("NB")
        && parcel
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

#[derive(Deserialize)]
struct Outcome {
    #[serde(rename = "StatusResponseList")]
    said: Vec<Said>,
    #[serde(rename = "ResultSendParcelsList", default)]
    parcels: Vec<Processed>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Processed {
    #[serde(default)]
    parcel_code: String,
    #[serde(rename = "parcelStateResponse", default)]
    said: Vec<Said>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    response_code: i64,
    #[serde(default)]
    response_text: String,
}

impl Said {
    fn is_fine(&self) -> bool {
        self.response_code == 1 || self.response_text.starts_with("INFO")
    }

    /// An error inside the Post, or a processing that has not ended.
    fn is_undecided(&self) -> bool {
        matches!(self.response_code, 2 | 16 | 18)
    }
}

/// The documentation of the API lists no codes. These have their names in
/// <https://github.com/foton/czech_post_b2b_client>.
fn refusal(code: i64, req: &ShipmentRequest) -> Error {
    let sender = |field| about("post_sender_refused", "check the account", field);
    match code {
        3 | 10 => sender(CUSTOMER),
        11 => sender(LOCATION),
        12 => sender(OFFICE),
        104 | 121 | 223 => about("parcel_too_heavy", "too heavy", MAX_WEIGHT),
        105 | 178 | 179 | 262 => about("parcel_too_valuable", "worth too much", MAX_CROWNS),
        106 | 177 => about("cod_over_limit", "more than it collects", MAX_CROWNS),
        403 => told("cod_not_in_contract", "no cash on delivery in the contract"),
        114 | 115 | 118 | 136 | 138 | 165 | 184 | 185 | 189 | 196 | 250 | 300 | 327 | 365 => {
            told("post_recipient_refused", "the recipient was refused")
        }
        117 | 247 | 309 | 409 => match &req.pickup_point {
            Some(point) => super::point_closed(NAME, point),
            None => carrier_refused(code.to_string()),
        },
        _ => carrier_refused(code.to_string()),
    }
}

pub(crate) async fn settle(
    c: &Carriers,
    s: &Settings,
    parcel: &str,
    req: &ShipmentRequest,
) -> Result<Settled, Error> {
    if is_number(parcel) {
        return Ok(Settled::Final);
    }
    let Some((_, transaction)) = parcel.split_once(REFERENCE_END) else {
        return Err(maybe_sent(parcel));
    };
    let path = format!("sendParcels/idTransaction/{transaction}");
    let until = tokio::time::Instant::now() + PATIENCE;
    let answer = loop {
        match send(c, s, &path, None, MAX_ANSWER_BYTES)
            .await
            .map_err(Error::from)
        {
            Ok((true, answer)) => break answer,
            Ok((false, _)) if tokio::time::Instant::now() < until => {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Ok((false, _)) => return Err(super::unavailable(NAME, "still being processed")),
            Err(Error::Field { .. }) => return Err(maybe_sent(parcel)),
            Err(e) => return Err(e),
        }
    };
    let outcome: Outcome = parse(&answer)?;
    let of_parcel = || outcome.parcels.iter().flat_map(|p| &p.said);
    if outcome
        .said
        .iter()
        .chain(of_parcel())
        .any(Said::is_undecided)
    {
        return Err(super::unavailable(NAME, "not processed yet"));
    }
    if outcome.said.iter().all(Said::is_fine) {
        let number = outcome.parcels.first().map(|p| p.parcel_code.clone());
        if let Some(number) = number.filter(|n| is_number(n)) {
            return Ok(Settled::Parcel(number));
        }
    }
    let wrong = of_parcel().chain(&outcome.said).find(|s| !s.is_fine());
    let Some(wrong) = wrong else {
        return Err(maybe_sent(parcel));
    };
    let code = wrong.response_code;
    tracing::warn!(code, "Česká pošta refused a parcel");
    Ok(Settled::Refused(refusal(code, req)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Printed {
    printing_header_result: PrintingResult,
    printing_data_result: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrintingResult {
    printing_status_response: Said,
}

pub(crate) async fn label(
    c: &Carriers,
    s: &Settings,
    announced: &Announced,
) -> Result<Label, Error> {
    let number = &announced.carrier_ref;
    let body = json!({
        "printingHeader": {
            "customerID": s.get(CUSTOMER),
            "contractNumber": s.get(CONTRACT),
            "idForm": 101,
            "shiftHorizontal": 0,
            "shiftVertical": 0,
        },
        "printingData": [number],
    });
    let path = for_contract(s, "parcelPrinting");
    let refused = |why: &str| carrier_refused(format!("{why}, {number}"));
    let max = MAX_LABEL_BYTES * 4 / 3;
    let answer = send(c, s, &path, Some(&body), max).await;
    let (_, answer) = answer.map_err(|failed| match failed.into() {
        Error::Field { field, .. } => refused(&field),
        e => e,
    })?;
    let printed: Printed = parse(&answer)?;
    let said = printed.printing_header_result.printing_status_response;
    if said.is_undecided() {
        return Err(super::unavailable(NAME, "the label was not made"));
    }
    if !said.is_fine() {
        return Err(refused(&said.response_code.to_string()));
    }
    let pdf = printed.printing_data_result.unwrap_or_default();
    let pdf = STANDARD.decode(pdf.trim()).ok();
    let pdf = pdf.filter(|pdf| pdf.starts_with(b"%PDF"));
    Ok(Label {
        carrier_ref: number.clone(),
        tracking_number: number.clone(),
        tracking_url: format!("https://www.balikovna.cz/cs/sledovat-balik/-/balik/{number}"),
        pdf: pdf.ok_or_else(|| super::unavailable(NAME, "label is not a PDF"))?,
    })
}

pub(crate) fn delete() -> Error {
    super::rejected(NAME, "cannot take a parcel back")
}

#[derive(Deserialize)]
struct Tracking {
    detail: Vec<Detail>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Detail {
    #[serde(default)]
    parcel_statuses: Vec<Status>,
}

#[derive(Deserialize)]
struct Status {
    id: String,
    date: String,
    text: String,
}

impl Status {
    /// <https://www.postaonline.cz/podanionline/ePOST-dokumentace/8134prehledObsah.html>. The API
    /// sends more, and no public document lists them.
    fn state(&self) -> Option<Tracked> {
        match self.id.as_str() {
            "95" | "96" | "97" | "98" | "9B" | "9E" | "9V" => Some(Tracked::Returned),
            "91" => Some(Tracked::Delivered),
            "21" | "51" | "75" | "81" | "82" | "8D" | "8E" | "8T" | "8U" | "8Z" => {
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
    let body = json!({ "parcelIds": [number], "language": "CZ" });
    let (_, answer) = send(c, s, "parcelStatus", Some(&body), MAX_ANSWER_BYTES).await?;
    let details = parse::<Tracking>(&answer)?.detail;
    let statuses: Vec<Status> = details
        .into_iter()
        .flat_map(|d| d.parcel_statuses)
        .collect();
    let has = |state| statuses.iter().any(|s| s.state() == Some(state));
    let state = [Tracked::Returned, Tracked::Delivered, Tracked::InTransit]
        .into_iter()
        .find(|state| has(*state))
        .unwrap_or(Tracked::Announced);
    let last = statuses.iter().max_by_key(|s| &s.date);
    let words = match state {
        Tracked::Returned => "returned to sender",
        _ => last.map_or("", |s| s.text.as_str()),
    };
    Ok((state, words.chars().take(200).collect()))
}
