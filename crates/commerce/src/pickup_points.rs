//! Pickup points of carriers that publish theirs as one open file per country (GLS), held in the
//! memory of each process.

use std::sync::Arc;
use std::time::{Duration, Instant};

use platform::Error;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::{Mutex, RwLock};

use crate::carriers::{read_capped, unavailable};
use crate::checkout::clean_pickup;
use crate::markets::invalid;
use crate::orders::PickupPoint;

const NAME: &str = "GLS";
const COUNTRIES: [&str; 3] = ["CZ", "SK", "HU"];
const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
const SHOWN: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointKind {
    Shop,
    Box,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningHours {
    pub first_day: u8,
    pub last_day: u8,
    pub times: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedPoint {
    pub place: PickupPoint,
    pub kind: PointKind,
    pub takes_cash: bool,
    pub hours: Vec<OpeningHours>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub total: usize,
    pub nearby: bool,
    pub points: Vec<ListedPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Known(ListedPoint),
    Gone,
    Unchecked,
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub renew_after: Duration,
    pub refuse_within: Duration,
    pub retry_after: Duration,
    pub timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            renew_after: Duration::from_secs(60 * 60),
            refuse_within: Duration::from_secs(10 * 60),
            retry_after: Duration::from_secs(60),
            timeout: Duration::from_secs(10),
        }
    }
}

pub struct PickupPoints {
    sources: [Arc<Source>; COUNTRIES.len()],
}

impl PickupPoints {
    /// `url` has `COUNTRY` where the country goes.
    pub fn new(http: &reqwest::Client, url: &str, timing: Timing) -> Self {
        Self {
            sources: COUNTRIES.map(|country| {
                Arc::new(Source {
                    country,
                    http: http.clone(),
                    url: url.replace("COUNTRY", &country.to_ascii_lowercase()),
                    timing,
                    held: RwLock::default(),
                    last_failure: Mutex::default(),
                })
            }),
        }
    }

    fn source(&self, country: &str) -> Option<&Arc<Source>> {
        self.sources.iter().find(|s| s.country == country)
    }

    pub async fn search(&self, country: &str, query: &str) -> Result<Found, Error> {
        let source = self
            .source(country)
            .ok_or_else(|| invalid("ship_to_not_allowed", "no pickup points in this country"))?;
        let query = query.trim();
        if !(2..=60).contains(&query.chars().count()) {
            return Err(invalid("invalid_search", "2-60 characters"));
        }
        let renew = source.timing.renew_after;
        let list = match source.held().await {
            None => source.at_most_old(renew).await?,
            Some(list) => {
                if list.loaded.elapsed() >= renew && source.last_failure.try_lock().is_ok() {
                    let source = Arc::clone(source);
                    tokio::spawn(async move { source.at_most_old(renew).await.map(drop) });
                }
                list
            }
        };
        Ok(list.search(query))
    }

    pub async fn find(&self, country: &str, id: &str) -> Lookup {
        let Some(source) = self.source(country) else {
            return Lookup::Gone;
        };
        let known = source.held().await.and_then(|list| list.point(id));
        let max_age = if known.is_some() {
            source.timing.renew_after
        } else {
            source.timing.refuse_within
        };
        match source.at_most_old(max_age).await {
            Ok(list) => list.point(id).map_or(Lookup::Gone, Lookup::Known),
            Err(_) => known.map_or(Lookup::Unchecked, Lookup::Known),
        }
    }
}

struct Source {
    country: &'static str,
    http: reqwest::Client,
    url: String,
    timing: Timing,
    held: RwLock<Option<Arc<List>>>,
    last_failure: Mutex<Option<Instant>>,
}

impl Source {
    async fn held(&self) -> Option<Arc<List>> {
        self.held.read().await.clone()
    }

    async fn at_most_old(&self, max_age: Duration) -> Result<Arc<List>, Error> {
        let young = |list: &Arc<List>| list.loaded.elapsed() < max_age;
        if let Some(list) = self.held().await.filter(young) {
            return Ok(list);
        }
        let mut last_failure = self.last_failure.lock().await;
        let held = self.held().await;
        if let Some(list) = held.clone().filter(young) {
            return Ok(list);
        }
        if last_failure.is_some_and(|at| at.elapsed() < self.timing.retry_after) {
            return Err(unavailable(NAME, "the list of points did not load"));
        }
        match self.load(held.map_or(0, |list| list.entries.len())).await {
            Ok(list) => {
                *last_failure = None;
                let list = Arc::new(list);
                *self.held.write().await = Some(Arc::clone(&list));
                Ok(list)
            }
            Err(error) => {
                *last_failure = Some(Instant::now());
                tracing::warn!(country = self.country, %error, "pickup points not loaded");
                Err(error)
            }
        }
    }

    async fn load(&self, held: usize) -> Result<List, Error> {
        let answer = self
            .http
            .get(&self.url)
            .timeout(self.timing.timeout)
            .send()
            .await
            .map_err(|e| unavailable(NAME, e))?;
        if !answer.status().is_success() {
            return Err(unavailable(NAME, format!("HTTP {}", answer.status())));
        }
        let body = read_capped(NAME, answer, MAX_FILE_BYTES).await?;
        let file: File =
            serde_json::from_slice(&body).map_err(|_| unavailable(NAME, "unexpected file"))?;
        let all = file.items.len();
        let (open, closed): (Vec<Record>, Vec<Record>) = file
            .items
            .into_iter()
            .filter_map(|item| serde_json::from_value(item).ok())
            .partition(Record::takes_parcels);
        let entries: Vec<Entry> = open
            .into_iter()
            .filter_map(|record| Entry::new(record, self.country))
            .collect();
        if entries.is_empty() || entries.len() * 2 < held {
            let detail = format!("{} points instead of {held}", entries.len());
            return Err(unavailable(NAME, detail));
        }
        tracing::info!(
            country = self.country,
            points = entries.len(),
            closed = closed.len(),
            unreadable = all - closed.len() - entries.len(),
            "pickup points loaded"
        );
        Ok(List {
            loaded: Instant::now(),
            entries,
        })
    }
}

#[derive(Deserialize)]
struct File {
    items: Vec<Value>,
}

#[derive(Deserialize)]
struct Record {
    id: String,
    name: String,
    contact: Contact,
    #[serde(default)]
    hours: Vec<Value>,
    features: Vec<String>,
    #[serde(rename = "type")]
    kind: RecordKind,
    #[serde(rename = "lockerSaturation")]
    saturation: Option<String>,
}

#[derive(Deserialize)]
struct Contact {
    #[serde(rename = "countryCode")]
    country: String,
    #[serde(rename = "postalCode")]
    zip: String,
    city: String,
    address: String,
}

#[derive(Deserialize)]
enum RecordKind {
    #[serde(rename = "parcel-shop")]
    Shop,
    #[serde(rename = "parcel-locker")]
    Box,
}

impl Record {
    fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }

    fn takes_parcels(&self) -> bool {
        self.has("delivery") && self.saturation.as_deref() != Some("outOfOrder")
    }
}

struct Entry {
    point: ListedPoint,
    town: Vec<String>,
    words: Vec<String>,
}

impl Entry {
    fn new(record: Record, country: &str) -> Option<Self> {
        let takes_cash = record.has("acceptsCash");
        let place = clean_pickup(&PickupPoint {
            id: record.id,
            name: record.name,
            street: record.contact.address,
            city: record.contact.city,
            zip: record.contact.zip.replace(' ', ""),
            country: record.contact.country,
        })
        .ok()
        .filter(|place| place.country == country)?;
        let town = words(&place.city);
        let mut all = town.clone();
        all.extend(words(&place.name));
        all.extend(words(&place.street));
        all.push(place.zip.clone());
        Some(Self {
            town,
            words: all,
            point: ListedPoint {
                place,
                kind: match record.kind {
                    RecordKind::Shop => PointKind::Shop,
                    RecordKind::Box => PointKind::Box,
                },
                takes_cash,
                hours: opening_hours(&record.hours),
            },
        })
    }
}

/// `[day, open, close]` or `[day, open, close, start of the break, end of the break]`.
fn day(row: &Value) -> Option<(u8, Vec<(String, String)>)> {
    let row = row.as_array()?;
    let day = u8::try_from(row.first()?.as_u64()?).ok()?;
    let times: Option<Vec<&str>> = row[1..]
        .iter()
        .map(|t| t.as_str().filter(|t| is_time(t)))
        .collect();
    let span = |from: &str, to: &str| (from.to_owned(), to.to_owned());
    let times = match times?[..] {
        [open, close] => vec![span(open, close)],
        [open, close, pause, again] => vec![span(open, pause), span(again, close)],
        _ => return None,
    };
    (1..=7).contains(&day).then_some((day, times))
}

fn is_time(t: &str) -> bool {
    matches!(t.as_bytes(), [h1, h2, b':', m1, m2] if [h1, h2, m1, m2].iter().all(|d| d.is_ascii_digit()))
}

fn opening_hours(rows: &[Value]) -> Vec<OpeningHours> {
    let mut hours: Vec<OpeningHours> = Vec::new();
    for (day, times) in rows.iter().filter_map(day) {
        match hours.last_mut() {
            Some(last) if last.last_day + 1 == day && last.times == times => last.last_day = day,
            _ => hours.push(OpeningHours {
                first_day: day,
                last_day: day,
                times,
            }),
        }
    }
    hours
}

struct List {
    loaded: Instant,
    entries: Vec<Entry>,
}

impl List {
    fn point(&self, id: &str) -> Option<ListedPoint> {
        self.entries
            .iter()
            .find(|e| e.point.place.id == id)
            .map(|e| e.point.clone())
    }

    fn search(&self, query: &str) -> Found {
        let digits: String = query.chars().filter(|c| !c.is_whitespace()).collect();
        if digits.bytes().all(|b| b.is_ascii_digit()) {
            return self.by_postcode(&digits);
        }
        let asked = words(query);
        let Some(first) = asked.first() else {
            return found(Vec::new(), false);
        };
        let mut hits: Vec<_> = self
            .entries
            .iter()
            .filter(|e| asked.iter().all(|a| e.words.iter().any(|w| starts(w, a))))
            .map(|e| {
                let rank = if e.town.len() >= asked.len()
                    && e.town.iter().zip(&asked).all(|(w, a)| starts(w, a))
                {
                    0
                } else if e.town.iter().any(|w| starts(w, first)) {
                    1
                } else {
                    2
                };
                let place = &e.point.place;
                ((rank, &e.town, &place.street, &place.id), &e.point)
            })
            .collect();
        hits.sort_by(|a, b| a.0.cmp(&b.0));
        found(hits.into_iter().map(|(_, p)| p).collect(), false)
    }

    fn by_postcode(&self, digits: &str) -> Found {
        let mut hits: Vec<_> = self
            .entries
            .iter()
            .filter_map(|e| {
                let place = &e.point.place;
                let area = if place.zip.len() == 4 { 2 } else { 3 };
                let exact = place.zip.starts_with(digits);
                let near = digits.len() == place.zip.len()
                    && digits.get(..area).is_some_and(|a| place.zip.starts_with(a));
                let away = match (place.zip.parse::<u32>(), digits.parse::<u32>()) {
                    (Ok(a), Ok(b)) if near => a.abs_diff(b),
                    _ => 0,
                };
                (exact || near).then_some((
                    (!exact, away, &place.zip, &e.town, &place.street, &place.id),
                    &e.point,
                ))
            })
            .collect();
        hits.sort_by(|a, b| a.0.cmp(&b.0));
        let nearby = hits.first().is_some_and(|(key, _)| key.0);
        found(hits.into_iter().map(|(_, p)| p).collect(), nearby)
    }
}

fn found(hits: Vec<&ListedPoint>, nearby: bool) -> Found {
    Found {
        total: hits.len(),
        nearby,
        points: hits.into_iter().take(SHOWN).cloned().collect(),
    }
}

fn starts(word: &str, asked: &str) -> bool {
    word == asked || (asked.chars().count() > 2 && word.starts_with(asked))
}

fn words(text: &str) -> Vec<String> {
    let folded: String = text
        .chars()
        .flat_map(char::to_lowercase)
        .map(plain)
        .collect();
    let mut out: Vec<String> = Vec::new();
    for word in folded.split(|c: char| !c.is_alphanumeric()) {
        let digits = |w: &str, n: usize| w.len() == n && w.bytes().all(|b| b.is_ascii_digit());
        match out.last_mut() {
            _ if word.is_empty() => {}
            Some(last) if digits(last, 3) && digits(word, 2) => last.push_str(word),
            _ => out.push(word.to_owned()),
        }
    }
    out
}

fn plain(c: char) -> char {
    match c {
        'á' | 'ä' | 'ą' => 'a',
        'ć' | 'č' => 'c',
        'ď' => 'd',
        'é' | 'ě' | 'ę' => 'e',
        'í' => 'i',
        'ĺ' | 'ľ' | 'ł' => 'l',
        'ň' | 'ń' => 'n',
        'ó' | 'ô' | 'ö' | 'ő' => 'o',
        'ŕ' | 'ř' => 'r',
        'ś' | 'š' => 's',
        'ť' => 't',
        'ú' | 'ů' | 'ü' | 'ű' => 'u',
        'ý' => 'y',
        'ź' | 'ž' | 'ż' => 'z',
        c => c,
    }
}
