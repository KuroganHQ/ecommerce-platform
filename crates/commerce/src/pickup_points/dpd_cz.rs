//! DPD Czechia's points, <https://pickup.dpd.cz/integrace/>. The list needs no key.

use reqwest::{Client, RequestBuilder, Url};
use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

use super::{PointKind, Record};
use crate::orders::PickupPoint;

pub(super) fn list(http: &Client, url: &str, country: &str) -> RequestBuilder {
    let number = if country == "SK" { "703" } else { "203" };
    http.get(address(url, "get-all", &[("country", number)]))
}

/// Without `crossboarder` the answer is limited to Czechia.
pub(super) fn one(http: &Client, url: &str, id: &str) -> RequestBuilder {
    let ask = [("id", id), ("crossboarder", "1")];
    http.get(address(url, "GetParcelShopById", &ask))
}

fn address(url: &str, call: &str, ask: &[(&str, &str)]) -> String {
    Url::parse_with_params(&format!("{url}/{call}"), ask)
        .map(String::from)
        .unwrap_or_default()
}

#[derive(Deserialize)]
struct Answer<'a> {
    code: u16,
    #[serde(borrow)]
    data: Option<&'a RawValue>,
}

#[derive(Deserialize)]
struct Items<'a> {
    #[serde(borrow)]
    items: Vec<&'a RawValue>,
}

pub(super) fn records(body: &[u8]) -> Option<Vec<Option<Record>>> {
    let answer: Answer<'_> = serde_json::from_slice(body).ok()?;
    let list: Items<'_> = serde_json::from_str(answer.data?.get()).ok()?;
    Some(list.items.into_iter().map(listed).collect())
}

/// `Some(None)`: DPD does not know the point. It says so with 404 inside an answer of 200.
pub(super) fn record(body: &[u8]) -> Option<Option<Record>> {
    let answer: Answer<'_> = serde_json::from_slice(body).ok()?;
    match (answer.code, answer.data) {
        (404, _) => Some(None),
        (200, Some(data)) => listed(data).map(Some),
        _ => None,
    }
}

fn listed(item: &RawValue) -> Option<Record> {
    Some(serde_json::from_str::<Listed>(item.get()).ok()?.record())
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    company: String,
    street: String,
    house_number: String,
    city: String,
    postcode: String,
    country_id: u16,
    #[serde(rename = "pickup_network_type")]
    kind: Kind,
    pickup_allowed: u8,
    cod_allowed: u8,
    #[serde(default)]
    hours: Vec<Day>,
}

#[derive(Deserialize)]
enum Kind {
    #[serde(rename = "pickup_point")]
    Shop,
    #[serde(rename = "dpd_box")]
    Box,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Day {
    day: u8,
    open_morning: String,
    close_morning: String,
    open_afternoon: String,
    close_afternoon: String,
}

impl Day {
    /// DPD writes "all day" as 0:00 or 0:01 to 23:59.
    fn row(self) -> Value {
        let times = [
            self.open_morning,
            self.close_morning,
            self.open_afternoon,
            self.close_afternoon,
        ];
        let times = times.into_iter().filter(|t| !t.is_empty());
        let times = times.map(|t| match t.as_str() {
            "00:01" => Value::from("00:00"),
            "23:59" => Value::from("24:00"),
            _ => Value::from(t),
        });
        std::iter::once(Value::from(self.day))
            .chain(times)
            .collect()
    }
}

impl Listed {
    fn record(self) -> Record {
        Record {
            place: PickupPoint {
                id: self.id,
                name: self.company,
                street: format!("{} {}", self.street.trim(), self.house_number.trim()),
                city: self.city,
                zip: self.postcode.replace(' ', ""),
                country: match self.country_id {
                    203 => "CZ".into(),
                    703 => "SK".into(),
                    other => other.to_string(),
                },
                takes_cash: Some(self.cod_allowed == 1),
            },
            kind: match self.kind {
                Kind::Shop => PointKind::Shop,
                Kind::Box => PointKind::Box,
            },
            hours: self.hours.into_iter().map(Day::row).collect(),
            takes_parcels: self.pickup_allowed == 1,
        }
    }
}
