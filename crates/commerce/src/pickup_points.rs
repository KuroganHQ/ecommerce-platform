use std::sync::Arc;
use std::time::{Duration, Instant};

use platform::Error;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_json::value::RawValue;
use tokio::sync::{Mutex, watch};
use utoipa::ToSchema;

use crate::carriers::{read_capped, unavailable};
use crate::checkout::clean_pickup;
use crate::markets::invalid;
use crate::orders::PickupPoint;

const NAME: &str = "GLS";
const COUNTRIES: [&str; 3] = ["CZ", "SK", "HU"];
const MAX_FILE_BYTES: usize = 16 * 1024 * 1024;
const SHOWN: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum PointKind {
    Shop,
    Box,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OpeningTime {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OpeningHours {
    /// 1 is Monday.
    pub first_day: u8,
    pub last_day: u8,
    pub times: Vec<OpeningTime>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ListedPoint {
    #[serde(flatten)]
    pub place: PickupPoint,
    pub kind: PointKind,
    pub hours: Vec<OpeningHours>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[schema(as = FoundPoints)]
pub struct Found {
    /// All points found, of which `points` has the first 20.
    pub total: usize,
    /// No point has the postcode asked for; these are the nearest ones.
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

#[derive(Clone)]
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
                    held: watch::Sender::default(),
                    last_failure: Arc::default(),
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
        let max_age = source.timing.renew_after;
        let list = match source.held() {
            None => source.at_most_old(max_age).await?,
            Some(list) => {
                source.renew(max_age);
                list
            }
        };
        Ok(list.search(query))
    }

    pub async fn find(&self, country: &str, id: &str) -> Lookup {
        let Some(source) = self.source(country) else {
            return Lookup::Gone;
        };
        let known = source.held().and_then(|list| list.point(id));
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
    held: watch::Sender<Option<Arc<List>>>,
    last_failure: Arc<Mutex<Option<Instant>>>,
}

impl Source {
    fn held(&self) -> Option<Arc<List>> {
        self.held.borrow().clone()
    }

    fn renew(self: &Arc<Self>, max_age: Duration) {
        let young = || self.held().filter(|list| list.loaded.elapsed() < max_age);
        if young().is_some() {
            return;
        }
        let Ok(mut last_failure) = Arc::clone(&self.last_failure).try_lock_owned() else {
            return;
        };
        let paused = last_failure.is_some_and(|at| at.elapsed() < self.timing.retry_after);
        if paused || young().is_some() {
            return;
        }
        let source = Arc::clone(self);
        tokio::spawn(async move {
            match source.load().await {
                Ok(list) => {
                    *last_failure = None;
                    source.held.send_replace(Some(Arc::new(list)));
                }
                Err(error) => {
                    *last_failure = Some(Instant::now());
                    tracing::warn!(country = source.country, %error, "pickup points not loaded");
                }
            }
        });
    }

    async fn at_most_old(self: &Arc<Self>, max_age: Duration) -> Result<Arc<List>, Error> {
        let asked = Instant::now();
        let young = |list: &Arc<List>| list.loaded >= asked || list.loaded.elapsed() < max_age;
        if let Some(list) = self.held().filter(young) {
            return Ok(list);
        }
        self.renew(max_age);
        drop(self.last_failure.lock().await);
        self.held()
            .filter(young)
            .ok_or_else(|| unavailable(NAME, "the list of points did not load"))
    }

    async fn load(&self) -> Result<List, Error> {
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
        let file: File<'_> =
            serde_json::from_slice(&body).map_err(|_| unavailable(NAME, "unexpected file"))?;
        let all = file.items.len();
        let (open, closed): (Vec<Record>, Vec<Record>) = file
            .items
            .into_iter()
            .filter_map(|item| serde_json::from_str(item.get()).ok())
            .partition(Record::takes_parcels);
        let entries: Vec<Entry> = open
            .into_iter()
            .filter_map(|record| Entry::new(record, self.country))
            .collect();
        let held = self.held().map_or(0, |list| list.entries.len());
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
struct File<'a> {
    #[serde(borrow)]
    items: Vec<&'a RawValue>,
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
        let mut place = clean_pickup(&PickupPoint {
            id: record.id,
            name: record.name,
            street: record.contact.address,
            city: record.contact.city,
            zip: record.contact.zip.replace(' ', ""),
            country: record.contact.country,
            takes_cash: None,
        })
        .ok()
        .filter(|place| place.country == country)?;
        place.takes_cash = Some(takes_cash);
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
                hours: opening_hours(&record.hours),
            },
        })
    }

    fn has(&self, mut asked: &[String]) -> bool {
        while let [word, rest @ ..] = asked {
            asked = match rest {
                [next, rest @ ..]
                    if self.point.place.zip.strip_prefix(word.as_str()) == Some(next) =>
                {
                    rest
                }
                _ if self.words.iter().any(|w| starts(w, word)) => rest,
                _ => return false,
            };
        }
        true
    }
}

fn day(row: &Value) -> Option<(u8, Vec<OpeningTime>)> {
    let row = row.as_array()?;
    let day = u8::try_from(row.first()?.as_u64()?).ok()?;
    let times: Option<Vec<&str>> = row[1..]
        .iter()
        .map(|t| t.as_str().filter(|t| is_time(t)))
        .collect();
    let spans = match times?[..] {
        [open, close] => vec![(open, close)],
        [open, close, pause, resume] if open < pause && pause < resume && resume < close => {
            vec![(open, pause), (resume, close)]
        }
        [open, close, again, end] if open < close && close <= again && again < end => {
            vec![(open, close), (again, end)]
        }
        [open, close, _, _] => vec![(open, close)],
        _ => return None,
    };
    let times: Vec<_> = spans
        .into_iter()
        .filter(|(from, to)| from != to)
        .map(|(from, to)| OpeningTime {
            from: from.to_owned(),
            to: to.to_owned(),
        })
        .collect();
    if times.is_empty() {
        return None;
    }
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
            .filter(|e| e.has(&asked))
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
    folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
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
