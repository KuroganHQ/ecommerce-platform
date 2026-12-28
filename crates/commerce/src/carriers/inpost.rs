//! InPost ShipX API (Poland), https://dokumentacja-inpost.atlassian.net/wiki/spaces/PL/pages/18153476.
//!
//! A shipment is created unpaid and costs money only once its offer is bought. A bought one can
//! no longer be cancelled at InPost.

use std::time::Duration;

use platform::Error;
use reqwest::Method;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::{
    Announced, Carriers, Field, FieldKind, Label, MAX_LABEL_BYTES, Module, ParcelSize, Settings,
    ShipmentRequest, TIMEOUT, TakenBack, Tracked,
};
use crate::money::Currency;
use crate::orders::PickupPoint;
use crate::shipping::Carrier;

const NAME: &str = "InPost";
const ORGANIZATION: &str = "organization_id";
pub(super) const TOKEN: &str = "token";
const PARCEL_SIZE: &str = "parcel_size";
pub(super) const COUNTRY: &str = "PL";
const LABEL_TIMEOUT: Duration = TIMEOUT.saturating_mul(2);
const MAX_ANSWER_BYTES: usize = 256 * 1024;
const MAX_CASH_MINOR: i64 = 500_000;
const MAX_WEIGHT_G: i64 = 50_000;
const MAX_WEIGHT_AT_A_POINT_G: i64 = 25_000;

pub(crate) const MODULE: Module = Module {
    key: "inpost",
    services: &[Carrier::InpostAddress, Carrier::InpostPoint],
    countries: &[COUNTRY],
    currencies: &[Currency::Pln],
    fields: &[
        Field {
            key: ORGANIZATION,
            kind: FieldKind::Text,
            secret: false,
            required: true,
            min_length: 1,
            max_length: 20,
            group: None,
        },
        Field {
            key: TOKEN,
            kind: FieldKind::Password,
            secret: true,
            required: true,
            min_length: 1,
            max_length: 1800,
            group: None,
        },
        Field {
            key: PARCEL_SIZE,
            kind: FieldKind::ParcelSize,
            secret: false,
            required: true,
            min_length: 1,
            max_length: 1,
            group: None,
        },
    ],
    test_mode: false,
    normalize: |s| {
        if !s.get(ORGANIZATION).bytes().all(|b| b.is_ascii_digit()) {
            return Err(super::refused(ORGANIZATION, "digits only"));
        }
        if !s.get(TOKEN).bytes().all(|b| b.is_ascii_graphic()) {
            return Err(super::refused(TOKEN, "no spaces or accents"));
        }
        ParcelSize::parse(s.get(PARCEL_SIZE))
            .map(|_| ())
            .ok_or_else(|| super::refused(PARCEL_SIZE, "A, B or C"))
    },
    public_key: |_| None,
};

fn height_mm(size: ParcelSize) -> u32 {
    match size {
        ParcelSize::A => 80,
        ParcelSize::B => 190,
        ParcelSize::C => 410,
    }
}

#[derive(Deserialize)]
struct Problem {
    #[serde(default)]
    error: String,
}

fn template(size: ParcelSize) -> &'static str {
    match size {
        ParcelSize::A => "small",
        ParcelSize::B => "medium",
        ParcelSize::C => "large",
    }
}

fn conflict(code: &'static str, detail: &str) -> Error {
    Error::Conflict {
        code,
        detail: detail.into(),
    }
}

/// A lost purchase may show late at InPost.
fn replace_shipment() -> Error {
    conflict("parcel_gone", "the unpaid shipment ended at InPost")
}

fn state_unknown(id: &str) -> Error {
    Error::ConflictOn {
        code: "carrier_state_unknown",
        detail: format!("it is not known whether InPost holds a paid label, parcel {id}"),
        field: id.to_owned(),
    }
}

fn not_ready(id: &str, seen: Option<&Shipment>, maybe_bought: bool) -> Error {
    match seen {
        _ if maybe_bought => state_unknown(id),
        Some(s) if s.status == "offers_prepared" && s.takes_cash() && s.transactions.is_empty() => {
            told(
                "carrier_bank_account_missing",
                "cash on delivery needs the bank account of the shop",
            )
        }
        Some(s) if !s.unpaid() || s.being_paid() => state_unknown(id),
        _ => super::unavailable(NAME, "no offer yet"),
    }
}

fn login_refused() -> Error {
    told(
        "carrier_login_refused",
        "the token or the organization was refused",
    )
}

fn payment_due() -> Error {
    told(
        "carrier_payment_due",
        "an invoice is unpaid or the balance is empty",
    )
}

fn told(code: &'static str, detail: &str) -> Error {
    Error::Validation {
        code,
        detail: format!("InPost: {detail}"),
    }
}

fn limit(code: &'static str, detail: &str, limit: &str) -> Error {
    Error::Field {
        code,
        detail: format!("InPost: {detail}"),
        field: limit.to_owned(),
    }
}

fn refusal(id: &str, key: String) -> Error {
    match key.as_str() {
        "resource_not_found" => state_unknown(id),
        "offer_expired" => replace_shipment(),
        "validation_failed" => told(
            "recipient_refused",
            "check the address, phone and e-mail of the recipient",
        ),
        "trucker_ID_is_not_set_for_organization" | "carrier_unavailable" | "no_carriers" => told(
            "carrier_contract_missing",
            "the account has no courier contract",
        ),
        "debt_collection" | "transaction_failed" => payment_due(),
        "access_forbidden" => login_refused(),
        _ => Error::Field {
            code: "carrier_refused",
            detail: "InPost refused the parcel".into(),
            field: key,
        },
    }
}

async fn send(
    c: &Carriers,
    s: &Settings,
    method: Method,
    path: &str,
    body: Option<&Value>,
    max: usize,
) -> Result<Result<Vec<u8>, String>, Error> {
    let mut req = c
        .http
        .request(method, format!("{}/v1/{path}", c.inpost_url))
        .bearer_auth(s.get(TOKEN))
        .timeout(TIMEOUT);
    if let Some(body) = body {
        req = req.json(body);
    }
    let res = req
        .send()
        .await
        .map_err(|e| super::unavailable(NAME, e.without_url()))?;
    let status = res.status().as_u16();
    let answer = super::read_capped(NAME, res, max).await?;
    match status {
        200..=299 => Ok(Ok(answer)),
        401 => Err(login_refused()),
        408 | 429 | 500.. => Err(super::unavailable(NAME, format!("HTTP {status}"))),
        _ => {
            let key = serde_json::from_slice::<Problem>(&answer)
                .map(|p| p.error)
                .unwrap_or_default();
            tracing::warn!(status, key, "InPost refused a request");
            Ok(Err(key))
        }
    }
}

fn parse<T: DeserializeOwned>(answer: &[u8]) -> Result<T, Error> {
    serde_json::from_slice(answer).map_err(|_| super::unavailable(NAME, "unexpected response"))
}

fn organization(s: &Settings) -> String {
    format!("organizations/{}", s.get(ORGANIZATION))
}

pub(crate) async fn check(c: &Carriers, s: &Settings) -> Result<(), Error> {
    send(c, s, Method::GET, &organization(s), None, MAX_ANSWER_BYTES)
        .await?
        .map(|_| ())
        .map_err(|key| super::rejected(NAME, key))
}

pub(super) fn polish_phone(phone: &str) -> Option<String> {
    let digits: String = phone.chars().filter(char::is_ascii_digit).collect();
    let national = if phone.trim_start_matches([' ', '(']).starts_with('+') {
        digits.strip_prefix("48")?
    } else {
        digits.strip_prefix("0048").unwrap_or(&digits)
    };
    (national.len() == 9).then(|| national.to_owned())
}

fn postcode(postcode: &str) -> Option<String> {
    let digits: String = postcode
        .chars()
        .filter(|c| !matches!(c, ' ' | '-'))
        .collect();
    (digits.len() == 5 && digits.bytes().all(|b| b.is_ascii_digit()))
        .then(|| format!("{}-{}", &digits[..2], &digits[2..]))
}

fn pln(minor: i64) -> Result<Value, Error> {
    let amount: Value =
        serde_json::from_str(&super::decimal(minor)).map_err(|e| Error::Internal(e.to_string()))?;
    Ok(json!({ "amount": amount, "currency": "PLN" }))
}

#[derive(Deserialize)]
struct Created {
    id: i64,
}

pub(crate) async fn refuse_closed(
    c: &Carriers,
    s: &Settings,
    req: &ShipmentRequest,
    point: &PickupPoint,
) -> Result<(), Error> {
    let Some(points) = &c.inpost_points else {
        return Ok(());
    };
    match points.open(s, &point.id).await {
        Ok(None) => Err(super::point_closed(NAME, point)),
        Ok(Some(now)) if req.cod_minor.is_some() && now.place.takes_cash == Some(false) => {
            Err(Error::Field {
                code: "point_takes_no_payment",
                detail: "InPost: this point no longer takes payment on delivery".into(),
                field: super::point_named(point),
            })
        }
        Ok(Some(_)) | Err(_) => Ok(()),
    }
}

pub(crate) async fn announce(
    c: &Carriers,
    s: &Settings,
    req: &ShipmentRequest,
) -> Result<Announced, Error> {
    let needs = |detail: &str| super::rejected(NAME, detail);
    if req.country != COUNTRY {
        return Err(needs("delivers in Poland only"));
    }
    if req.currency != Currency::Pln.code() {
        return Err(needs("the order has to be in PLN"));
    }
    if req.cod_minor.is_some_and(|cash| cash > MAX_CASH_MINOR) {
        let detail = "more than InPost collects in cash";
        return Err(limit("cod_over_limit", detail, "5\u{a0}000 PLN"));
    }
    let point = req.pickup_point.as_ref();
    let max_weight = point.map_or(MAX_WEIGHT_G, |_| MAX_WEIGHT_AT_A_POINT_G);
    if req.weight_g > max_weight {
        let max = format!("{} kg", max_weight / 1000);
        return Err(limit("parcel_too_heavy", "too heavy", &max));
    }
    let phone = req.phone.as_deref().and_then(polish_phone);
    let phone = phone.ok_or_else(|| {
        told(
            "polish_phone_needed",
            "a Polish phone number with 9 digits is needed",
        )
    })?;
    let size = req
        .parcel_size
        .or_else(|| ParcelSize::parse(s.get(PARCEL_SIZE)));
    let size = size.ok_or_else(|| Error::Internal("stored InPost parcel size".into()))?;
    let name = req.recipient_name.trim().split_once(char::is_whitespace);
    let company = req.company.as_deref();
    let company = company.or(name.is_none().then_some(req.recipient_name.as_str()));
    let cash = req.cod_minor.map(pln).transpose()?;
    let mut body = json!({
        "only_choice_of_offer": true,
        "reference": super::gls::reference(req),
        "cod": cash,
        "insurance": cash,
        "receiver": {
            "company_name": company,
            "first_name": name.map(|(first, _)| first),
            "last_name": name.map(|(_, last)| last.trim_start()),
            "email": req.email,
            "phone": phone,
        },
    });
    if let Some(point) = point {
        body["service"] = json!("inpost_locker_standard");
        body["custom_attributes"] = json!({ "target_point": point.id });
        body["parcels"] = json!([{ "id": "1", "template": template(size) }]);
    } else {
        let post_code = postcode(&req.postal_code).ok_or_else(|| {
            told(
                "polish_postcode_needed",
                "the postcode has to be like 02-677",
            )
        })?;
        body["service"] = json!("inpost_courier_standard");
        body["receiver"]["address"] = json!({
            "line1": req.street,
            "city": req.city,
            "post_code": post_code,
            "country_code": COUNTRY,
        });
        body["parcels"] = json!([{
            "id": "1",
            "dimensions": { "length": 380, "width": 640, "height": height_mm(size), "unit": "mm" },
            "weight": { "amount": req.weight_g.max(1000) as f64 / 1000.0, "unit": "kg" },
        }]);
    }
    let path = format!("{}/shipments", organization(s));
    let answer = send(c, s, Method::POST, &path, Some(&body), MAX_ANSWER_BYTES)
        .await?
        .map_err(|key| match key.as_str() {
            "resource_not_found" => login_refused(),
            "carrier_unavailable" if point.is_some() => {
                told("points_not_allowed", "the account may not send to points")
            }
            _ => refusal("", key),
        })?;
    Ok(Announced {
        carrier_ref: parse::<Created>(&answer)?.id.to_string(),
        tracking_number: None,
        tracking_url: None,
    })
}

#[derive(Deserialize)]
struct Shipment {
    status: String,
    tracking_number: Option<String>,
    return_tracking_number: Option<String>,
    cod: Option<Cash>,
    selected_offer: Option<Offer>,
    #[serde(default)]
    transactions: Vec<Transaction>,
}

#[derive(Deserialize)]
struct Cash {
    amount: Option<f64>,
}

#[derive(Deserialize)]
struct Offer {
    id: i64,
    status: String,
}

#[derive(Deserialize)]
struct Transaction {
    status: String,
}

impl Shipment {
    fn unpaid(&self) -> bool {
        matches!(
            self.status.as_str(),
            "created" | "offers_prepared" | "offer_selected"
        )
    }

    fn takes_cash(&self) -> bool {
        self.cod.as_ref().is_some_and(|cod| cod.amount.is_some())
    }

    fn state(&self) -> Tracked {
        match self.status.as_str() {
            _ if self.return_tracking_number.is_some() => Tracked::Returned,
            "created" | "offers_prepared" | "offer_selected" | "confirmed" => Tracked::Announced,
            "delivered" => Tracked::Delivered,
            "returned_to_sender" => Tracked::Returned,
            "canceled" => Tracked::Cancelled,
            _ => Tracked::InTransit,
        }
    }

    fn payments(&self, status: &str) -> usize {
        let payments = self.transactions.iter();
        payments.filter(|t| t.status == status).count()
    }

    fn being_paid(&self) -> bool {
        self.payments("initiated") > 0
    }

    fn ended(&self) -> bool {
        let offer = self.selected_offer.as_ref();
        offer.is_some_and(|o| o.status == "expired")
    }
}

async fn shipment(c: &Carriers, s: &Settings, id: &str) -> Result<Shipment, Error> {
    let path = format!("shipments/{id}");
    let answer = send(c, s, Method::GET, &path, None, MAX_ANSWER_BYTES).await?;
    parse(&answer.map_err(|key| refusal(id, key))?)
}

pub(crate) async fn label(
    c: &Carriers,
    s: &Settings,
    announced: &Announced,
    maybe_bought: &mut bool,
) -> Result<Label, Error> {
    let id = &announced.carrier_ref;
    let mut seen = None;
    let run = pay_and_load(c, s, id, maybe_bought, &mut seen);
    let done = tokio::time::timeout(LABEL_TIMEOUT, run).await;
    match done {
        Err(_) => Err(not_ready(id, seen.as_ref(), *maybe_bought)),
        Ok(Err(Error::Unavailable(_))) if *maybe_bought => Err(state_unknown(id)),
        Ok(done) => done,
    }
}

async fn pay_and_load(
    c: &Carriers,
    s: &Settings,
    id: &str,
    maybe_bought: &mut bool,
    seen: &mut Option<Shipment>,
) -> Result<Label, Error> {
    let mut failed_before_buying = None;
    let tracking_number = loop {
        let now = seen.insert(shipment(c, s, id).await?);
        if !now.unpaid() {
            *maybe_bought = false;
            if let Some(number) = now.tracking_number.clone() {
                break number;
            }
        } else if let Some(failed) = failed_before_buying {
            if now.payments("failure") > failed {
                *maybe_bought = false;
                return Err(payment_due());
            }
        } else if !now.being_paid() {
            if now.ended() {
                *maybe_bought = false;
                return Err(replace_shipment());
            }
            if let (false, "offer_selected", Some(offer)) =
                (*maybe_bought, now.status.as_str(), &now.selected_offer)
            {
                *maybe_bought = true;
                let answer = buy(c, s, id, offer.id).await;
                let refused = answer.as_ref().err();
                *maybe_bought = refused.is_none_or(|e| matches!(e, Error::Unavailable(_)));
                answer?;
                failed_before_buying = Some(now.payments("failure"));
                continue;
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    };
    let path = format!("shipments/{id}/label?format=pdf&type=A6");
    let pdf = send(c, s, Method::GET, &path, None, MAX_LABEL_BYTES)
        .await?
        .map_err(|key| refusal(id, key))?;
    if !pdf.starts_with(b"%PDF") {
        return Err(super::unavailable(NAME, "label is not a PDF"));
    }
    Ok(Label {
        carrier_ref: id.to_owned(),
        tracking_url: format!("https://inpost.pl/sledzenie-przesylek?number={tracking_number}"),
        tracking_number,
        pdf,
    })
}

async fn buy(c: &Carriers, s: &Settings, id: &str, offer: i64) -> Result<(), Error> {
    let path = format!("shipments/{id}/buy");
    let body = json!({ "offer_id": offer });
    match send(c, s, Method::POST, &path, Some(&body), MAX_ANSWER_BYTES).await? {
        Ok(_) => Ok(()),
        Err(key) if key == "offer_unavailable" => Ok(()),
        Err(key) => Err(refusal(id, key)),
    }
}

pub(crate) async fn give_up_unsold(
    c: &Carriers,
    s: &Settings,
    id: &str,
) -> Result<TakenBack, Error> {
    let now = shipment(c, s, id).await?;
    if !now.unpaid() {
        return Ok(TakenBack::AlreadySold);
    }
    if now.being_paid() {
        return Err(state_unknown(id));
    }
    Ok(TakenBack::Yes)
}

pub(crate) async fn delete(c: &Carriers, s: &Settings, carrier_ref: &str) -> Result<(), Error> {
    let path = format!("shipments/{carrier_ref}");
    match send(c, s, Method::DELETE, &path, None, MAX_ANSWER_BYTES).await? {
        Ok(_) => return Ok(()),
        Err(key) if key == "invalid_action" => {}
        Err(key) => return Err(refusal(carrier_ref, key)),
    }
    let now = shipment(c, s, carrier_ref).await?;
    if !now.unpaid() {
        return Err(conflict(
            super::PAID_LABEL_LEFT,
            "InPost cannot cancel a paid label, destroy it",
        ));
    }
    if now.being_paid() || !now.ended() {
        return Err(state_unknown(carrier_ref));
    }
    Ok(())
}

pub(crate) async fn track(
    c: &Carriers,
    s: &Settings,
    carrier_ref: &str,
) -> Result<(Tracked, String), Error> {
    let now = shipment(c, s, carrier_ref).await?;
    let state = now.state();
    let said = match state {
        Tracked::Returned => "returned_to_sender",
        _ => now.status.as_str(),
    };
    Ok((state, said.replace('_', " ")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_polish_phones_and_postcodes_only() {
        for (phone, nine) in [
            ("+48 888 000 000", Some("888000000")),
            ("0048888000000", Some("888000000")),
            ("888-000-000", Some("888000000")),
            ("(+48) 888 000 000", Some("888000000")),
            ("(+420) 777 000 000", None),
            ("+420 777 000 000", None),
            ("12345678", None),
        ] {
            assert_eq!(polish_phone(phone).as_deref(), nine, "{phone}");
        }
        for (given, sent) in [
            ("02-677", Some("02-677")),
            ("02677", Some("02-677")),
            ("02 677", Some("02-677")),
            ("1100", None),
            ("SW1A1", None),
        ] {
            assert_eq!(postcode(given).as_deref(), sent, "{given}");
        }
    }

    #[tokio::test]
    async fn a_purchase_cut_off_before_its_answer_may_be_paid() {
        let sent = std::sync::Arc::new(tokio::sync::Notify::new());
        let buys = sent.clone();
        let offer =
            json!({"status": "offer_selected", "selected_offer": {"id": 7, "status": "selected"}});
        let router = axum::Router::new()
            .route("/v1/shipments/1", axum::routing::get(axum::Json(offer)))
            .route(
                "/v1/shipments/1/buy",
                axum::routing::post(async move || {
                    buys.notify_one();
                    std::future::pending::<()>().await;
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let other = || "http://127.0.0.1:1".to_owned();
        let c = Carriers::new(other(), other(), other(), other(), url, other(), None).unwrap();

        let (s, mut maybe_bought, mut seen) = (Settings::default(), false, None);
        tokio::select! {
            _ = pay_and_load(&c, &s, "1", &mut maybe_bought, &mut seen) => panic!("not answered"),
            () = sent.notified() => {}
        }
        assert!(maybe_bought);
    }

    #[test]
    fn only_unpaid_cash_on_delivery_without_an_offer_misses_a_bank_account() {
        let code = |status: &str, cod: Value, transactions: Value| {
            let answer = json!({"status": status, "cod": cod, "transactions": transactions});
            let seen: Shipment = serde_json::from_value(answer).unwrap();
            let bought = |maybe| not_ready("7", Some(&seen), maybe).code();
            assert_eq!(bought(true), "carrier_state_unknown");
            bought(false)
        };
        let cash = || json!({"amount": 10.0, "currency": "PLN"});
        let missing = "carrier_bank_account_missing";
        let unknown = "carrier_state_unknown";
        let try_again = crate::carriers::unavailable(NAME, "").code();
        assert_eq!(code("offers_prepared", cash(), json!([])), missing);
        assert_eq!(
            code("offers_prepared", json!({"amount": null}), json!([])),
            try_again
        );
        assert_eq!(code("offers_prepared", Value::Null, json!([])), try_again);
        assert_eq!(code("offer_selected", cash(), json!([])), try_again);
        let paying = json!([{"status": "initiated"}]);
        assert_eq!(code("offers_prepared", cash(), paying), unknown);
        assert_eq!(code("confirmed", Value::Null, json!([])), unknown);
        assert_eq!(not_ready("7", None, false).code(), try_again);
        assert_eq!(not_ready("7", None, true).code(), unknown);
    }
}
