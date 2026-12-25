use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use platform::Error;
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Settings, read_capped, unavailable};
use crate::checkout::clean_pickup;
use crate::markets::invalid;
use crate::orders::PickupPoint;
use crate::pickup_points::{Found, ListedPoint, Lookup, PointKind, SHOWN, opening_hours};

const NAME: &str = "InPost";
const TIMEOUT: Duration = Duration::from_secs(5);
const KEPT: Duration = Duration::from_secs(10 * 60);
const MAX_KEPT: usize = 2_000;
const MAX_ANSWER_BYTES: usize = 1024 * 1024;
const APP_ONLY: &str = "006";
const SMALL_WORDS: [&str; 5] = ["nad", "pod", "na", "w", "we"];
const DAYS: [&str; 7] = ["PN", "WT", "SR", "CZ", "PT", "SB", "ND"];

type Kept = HashMap<(Uuid, Vec<(&'static str, String)>), (Instant, Found)>;

#[derive(Clone)]
pub struct InpostPoints {
    http: reqwest::Client,
    url: String,
    kept: Arc<Mutex<Kept>>,
}

impl InpostPoints {
    pub(super) fn new(http: &reqwest::Client, url: &str) -> Self {
        Self {
            http: http.clone(),
            url: format!("{}/v1/points", url.trim_end_matches('/')),
            kept: Arc::default(),
        }
    }

    pub(super) async fn search(
        &self,
        tenant: Uuid,
        shop: &Settings,
        query: &str,
    ) -> Result<Found, Error> {
        let query = query.trim();
        if !(2..=60).contains(&query.chars().count()) {
            return Err(invalid("invalid_search", "2-60 characters"));
        }
        let near = postcode(query);
        let question = question(query, near.as_deref());
        let known = self.kept(|kept| kept.get(&(tenant, question.clone())).cloned());
        if let Some((_, found)) = known {
            return Ok(found);
        }
        let list = self.ask(shop, &question).await?;
        let points: Vec<_> = list.items.into_iter().filter_map(Record::open).collect();
        let found = Found {
            total: near.as_ref().map_or(list.count, |_| points.len()),
            nearby: near.is_some_and(|code| points.iter().all(|p| p.place.zip != code)),
            points,
        };
        self.kept(|kept| {
            if kept.len() < MAX_KEPT {
                kept.insert((tenant, question), (Instant::now(), found.clone()));
            }
        });
        Ok(found)
    }

    pub(super) async fn open(
        &self,
        shop: &Settings,
        id: &str,
    ) -> Result<Option<ListedPoint>, Error> {
        let list = self.ask(shop, &[("name", id.to_owned())]).await?;
        let mut points = list.items.into_iter().filter_map(Record::open);
        Ok(points.find(|p| p.place.id == id))
    }

    pub(super) async fn find(&self, tenant: Uuid, shop: &Settings, id: &str) -> Lookup {
        match self.open(shop, id).await {
            Ok(found) => found.map_or(Lookup::Gone, Lookup::Known),
            Err(error) => {
                tracing::warn!(%error, "pickup point not checked");
                let seen = self.kept(|kept| {
                    let mut answers = kept.iter().filter(|((shop, _), _)| *shop == tenant);
                    answers.find_map(|(_, (_, found))| {
                        found.points.iter().find(|p| p.place.id == id).cloned()
                    })
                });
                seen.map_or(Lookup::Unchecked, Lookup::Known)
            }
        }
    }

    fn kept<T>(&self, use_it: impl FnOnce(&mut Kept) -> T) -> T {
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        kept.retain(|_, (at, _)| at.elapsed() < KEPT);
        use_it(&mut kept)
    }

    async fn ask(&self, shop: &Settings, params: &[(&str, String)]) -> Result<List, Error> {
        let url = Url::parse_with_params(&self.url, params)
            .map_err(|e| Error::Internal(format!("INPOST_POINTS_URL: {e}")))?;
        let answer = self
            .http
            .get(url)
            .bearer_auth(shop.get(super::inpost::TOKEN))
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|e| unavailable(NAME, e.without_url()))?;
        if !answer.status().is_success() {
            return Err(unavailable(NAME, format!("HTTP {}", answer.status())));
        }
        let body = read_capped(NAME, answer, MAX_ANSWER_BYTES).await?;
        serde_json::from_slice(&body).map_err(|_| unavailable(NAME, "unexpected list of points"))
    }
}

fn postcode(query: &str) -> Option<String> {
    let digits: String = query.chars().filter(|c| !matches!(c, ' ' | '-')).collect();
    let is_one = digits.len() == 5 && digits.bytes().all(|b| b.is_ascii_digit());
    is_one.then(|| format!("{}-{}", &digits[..2], &digits[2..]))
}

fn question(query: &str, near: Option<&str>) -> Vec<(&'static str, String)> {
    let collecting = ("type", "parcel_locker".to_owned());
    let shown = ("per_page", SHOWN.to_string());
    if let Some(near) = near {
        return vec![
            collecting,
            ("relative_post_code", near.to_owned()),
            ("sort_by", "distance_to_relative_point".to_owned()),
            ("max_distance", "50000".to_owned()),
            ("limit", SHOWN.to_string()),
            shown,
        ];
    }
    let code = |c: char| c.is_ascii_alphanumeric() || c == '-';
    if query.chars().all(code) && query.contains(|c: char| c.is_ascii_digit()) {
        return vec![("name", query.to_ascii_uppercase())];
    }
    vec![collecting, ("city", town(query)), shown]
}

fn town(query: &str) -> String {
    if query.chars().any(char::is_uppercase) {
        return query.to_owned();
    }
    let word = |word: &str| {
        let mut letters = word.chars();
        match letters.next() {
            Some(first) if !SMALL_WORDS.contains(&word.trim_end()) => {
                first.to_uppercase().chain(letters).collect()
            }
            _ => word.to_owned(),
        }
    };
    query.split_inclusive([' ', '-']).map(word).collect()
}

#[derive(Deserialize)]
struct List {
    count: usize,
    items: Vec<Record>,
}

#[derive(Deserialize)]
struct Record {
    name: String,
    status: String,
    location_description: Option<String>,
    opening_hours: Option<String>,
    address: Address,
    address_details: Details,
    functions: Vec<String>,
    partner_id: Option<i64>,
    #[serde(default)]
    payment_available: bool,
    physical_type_mapped: Option<String>,
}

#[derive(Deserialize)]
struct Address {
    line1: Option<String>,
}

#[derive(Deserialize)]
struct Details {
    city: Option<String>,
    post_code: Option<String>,
}

impl Record {
    fn open(self) -> Option<ListedPoint> {
        if self.status != "Operating" || !self.functions.iter().any(|f| f == "parcel_collect") {
            return None;
        }
        let kind = match self.partner_id {
            Some(0) => PointKind::Box,
            _ => PointKind::Shop,
        };
        let sort = match kind {
            PointKind::Box => "Paczkomat",
            PointKind::Shop => "PaczkoPunkt",
        };
        let known = |text: Option<String>| text.filter(|t| !t.trim().is_empty());
        let place = known(self.location_description);
        let place = place.map_or_else(String::new, |place| format!(", {place}"));
        let name = format!("{sort} {}{place}", self.name);
        let city = known(self.address_details.city)?;
        let mut place = clean_pickup(&PickupPoint {
            id: self.name,
            name: name.chars().take(200).collect(),
            street: known(self.address.line1).unwrap_or_else(|| city.clone()),
            city,
            zip: self.address_details.post_code?,
            country: super::inpost::COUNTRY.to_owned(),
            takes_cash: None,
        })
        .ok()?;
        place.takes_cash = Some(self.payment_available);
        Some(ListedPoint {
            place,
            kind,
            hours: opening_hours(&parse_inpost_hours(
                self.opening_hours.as_deref().unwrap_or_default(),
            )),
            needs_app: self.physical_type_mapped.as_deref() == Some(APP_ONLY),
        })
    }
}

fn parse_inpost_hours(text: &str) -> Vec<Value> {
    if text.trim() == "24/7" {
        return (1..=7).map(|day| json!([day, "00:00", "24:00"])).collect();
    }
    let day = |name: &str| DAYS.iter().position(|d| *d == name);
    let time = |t: &str| match t.split_once(':') {
        Some((h, m)) => format!("{h:0>2}:{m}"),
        None => format!("{t:0>2}:00"),
    };
    let words: Vec<_> = text.split_whitespace().collect();
    let mut rows = Vec::new();
    for pair in words.chunks(2) {
        let [days, times] = pair else {
            return Vec::new();
        };
        let (from, to) = days.split_once('-').unwrap_or((days, days));
        let (Some(from), Some(to), Some((open, close))) =
            (day(from), day(to), times.split_once('-'))
        else {
            return Vec::new();
        };
        rows.extend((from..=to).map(|day| json!([day + 1, time(open), time(close)])));
    }
    rows
}
