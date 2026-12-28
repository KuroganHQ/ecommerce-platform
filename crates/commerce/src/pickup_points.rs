mod balikovna;
mod dpd_cz;
mod gls;

use std::sync::Arc;
use std::time::{Duration, Instant};

use platform::Error;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Mutex, watch};
use utoipa::ToSchema;

use crate::carriers::{read_capped, unavailable};
use crate::checkout::clean_pickup;
use crate::markets::invalid;
use crate::orders::PickupPoint;

pub(crate) const SHOWN: usize = 20;
const ONE_POINT_TIMEOUT: Duration = Duration::from_secs(5);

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
    /// The customer opens this box with the carrier's app only.
    pub needs_app: bool,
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

impl Timing {
    /// DPD renews its list once a day, and the Czech one has 20 MB.
    pub fn dpd_cz() -> Self {
        Self {
            renew_after: Duration::from_secs(6 * 60 * 60),
            timeout: Duration::from_secs(30),
            ..Self::default()
        }
    }

    /// Česká pošta renews its list once a day, and it has 27 MB.
    pub fn balikovna() -> Self {
        let renew_after = Duration::from_secs(6 * 60 * 60);
        Self {
            renew_after,
            refuse_within: renew_after,
            timeout: Duration::from_secs(60),
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Format {
    Gls,
    DpdCz,
    Balikovna,
}

impl Format {
    fn name(self) -> &'static str {
        match self {
            Self::Gls => "GLS",
            Self::DpdCz => "DPD",
            Self::Balikovna => "Balíkovna",
        }
    }

    fn max_bytes(self) -> usize {
        match self {
            Self::Gls => 16 * 1024 * 1024,
            Self::DpdCz => 32 * 1024 * 1024,
            Self::Balikovna => 64 * 1024 * 1024,
        }
    }

    /// The records of a list; one that cannot be read is `None`.
    fn records(self, body: &[u8]) -> Option<Vec<Option<Record>>> {
        match self {
            Self::Gls => gls::records(body),
            Self::DpdCz => dpd_cz::records(body),
            Self::Balikovna => balikovna::records(body),
        }
    }
}

/// A point as a carrier lists it.
struct Record {
    place: PickupPoint,
    kind: PointKind,
    /// A day, then the times it opens and closes.
    hours: Vec<Value>,
    takes_parcels: bool,
}

#[derive(Clone)]
pub struct PickupPoints {
    sources: Vec<Arc<Source>>,
}

impl PickupPoints {
    /// `url` has `COUNTRY` where the country goes.
    pub fn new(http: &reqwest::Client, url: &str, timing: Timing) -> Self {
        let url = |country: &str| url.replace("COUNTRY", &country.to_ascii_lowercase());
        let source = |country| Source::new(http, Format::Gls, country, url(country), timing);
        Self {
            sources: ["CZ", "SK", "HU"].map(source).into(),
        }
    }

    /// `url` is the base of DPD Czechia's points API, which lists both countries.
    pub fn dpd_cz(http: &reqwest::Client, url: &str, timing: Timing) -> Self {
        let source = |country| Source::new(http, Format::DpdCz, country, url.to_owned(), timing);
        Self {
            sources: ["CZ", "SK"].map(source).into(),
        }
    }

    pub fn balikovna(http: &reqwest::Client, url: &str, timing: Timing) -> Self {
        let source = Source::new(http, Format::Balikovna, "CZ", url.to_owned(), timing);
        Self {
            sources: vec![source],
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
        if let Format::DpdCz = source.format {
            return match source.ask_for_one(id).await {
                Ok(found) => found.map_or(Lookup::Gone, Lookup::Known),
                Err(error) => {
                    tracing::warn!(country, %error, "pickup point not checked");
                    known.map_or(Lookup::Unchecked, Lookup::Known)
                }
            };
        }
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
    format: Format,
    country: &'static str,
    http: reqwest::Client,
    url: String,
    timing: Timing,
    held: watch::Sender<Option<Arc<List>>>,
    last_failure: Arc<Mutex<Option<Instant>>>,
}

impl Source {
    fn new(
        http: &reqwest::Client,
        format: Format,
        country: &'static str,
        url: String,
        timing: Timing,
    ) -> Arc<Self> {
        Arc::new(Self {
            format,
            country,
            http: http.clone(),
            url,
            timing,
            held: watch::Sender::default(),
            last_failure: Arc::default(),
        })
    }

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
            .ok_or_else(|| unavailable(self.format.name(), "the list of points did not load"))
    }

    async fn answer(
        &self,
        ask: reqwest::RequestBuilder,
        timeout: Duration,
    ) -> Result<Vec<u8>, Error> {
        let name = self.format.name();
        let answer = ask.timeout(timeout).send().await;
        let answer = answer.map_err(|e| unavailable(name, e))?;
        if !answer.status().is_success() {
            return Err(unavailable(name, format!("HTTP {}", answer.status())));
        }
        read_capped(name, answer, self.format.max_bytes()).await
    }

    async fn ask_for_one(&self, id: &str) -> Result<Option<ListedPoint>, Error> {
        let ask = dpd_cz::one(&self.http, &self.url, id);
        let body = self.answer(ask, ONE_POINT_TIMEOUT).await?;
        let record = dpd_cz::record(&body)
            .ok_or_else(|| unavailable(self.format.name(), "unexpected answer"))?;
        Ok(record
            .filter(|r| r.takes_parcels)
            .and_then(|r| Entry::new(r, self.country))
            .map(|entry| entry.point))
    }

    async fn load(&self) -> Result<List, Error> {
        let ask = match self.format {
            Format::Gls | Format::Balikovna => self.http.get(&self.url),
            Format::DpdCz => dpd_cz::list(&self.http, &self.url, self.country),
        };
        let body = self.answer(ask, self.timing.timeout).await?;
        let name = self.format.name();
        let records = self.format.records(&body);
        let records = records.ok_or_else(|| unavailable(name, "unexpected file"))?;
        let all = records.len();
        let (open, closed): (Vec<Record>, Vec<Record>) =
            records.into_iter().flatten().partition(|r| r.takes_parcels);
        let entries: Vec<Entry> = open
            .into_iter()
            .filter_map(|record| Entry::new(record, self.country))
            .collect();
        let held = self.held().map_or(0, |list| list.entries.len());
        if entries.is_empty() || entries.len() * 2 < held {
            let detail = format!("{} points instead of {held}", entries.len());
            return Err(unavailable(name, detail));
        }
        tracing::info!(
            carrier = name,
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

struct Entry {
    point: ListedPoint,
    town: Vec<String>,
    words: Vec<String>,
}

impl Entry {
    fn new(record: Record, country: &str) -> Option<Self> {
        let takes_cash = record.place.takes_cash;
        let mut place = clean_pickup(&record.place)
            .ok()
            .filter(|place| place.country == country)?;
        place.takes_cash = takes_cash;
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
                kind: record.kind,
                hours: opening_hours(&record.hours),
                needs_app: false,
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
        [open, close, second, end, third, last] => {
            vec![(open, close), (second, end), (third, last)]
        }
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

pub(crate) fn opening_hours(rows: &[Value]) -> Vec<OpeningHours> {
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
