use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::{TimeDelta, Utc};
use platform::http::{Answer, FetchError, KeyedClient, Limits, SafeClient};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde_json::Value;

use super::answer::{id, text};
use crate::moving::html::OldShop;
use crate::moving::reader::ReadError;
use crate::moving::tabular::note;

const LIMITS: Limits = Limits {
    max_bytes: 20 * 1024 * 1024,
    timeout: Duration::from_secs(30),
};
/// What one turn may take from the old shop, all its lists together: anybody can name a server.
const MAX_BYTES: u64 = 50 * 1024 * 1024;
const MAX_TIME: Duration = Duration::from_secs(5 * 60);
/// The most WordPress gives at once.
const PAGE: u64 = 100;
const MAX_ENTITIES: u64 = 1_000_000;
const MAX_PAGES_AT_ONCE: u64 = 100;
const MAX_SPELLINGS: usize = 3;
const BREATH: Duration = Duration::from_secs(2);
pub(super) const SETTINGS: &str = "settings";
const MAX_WAIT: TimeDelta = TimeDelta::hours(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Api {
    Shop,
    Content,
}

pub(super) struct Site {
    shop: KeyedClient,
    content: KeyedClient,
    name: String,
    pub signed_in: bool,
    /// `?rest_route=` instead of `wp-json/`, for a site without permalinks.
    by_query: bool,
    opened: Instant,
    received: AtomicU64,
}

pub(super) struct Window {
    pub items: Vec<Value>,
    pub total: Option<u64>,
    pub next: Option<String>,
}

fn basic(user: &str, password: &str) -> HeaderMap {
    let value = format!("Basic {}", STANDARD.encode(format!("{user}:{password}")));
    let mut headers = HeaderMap::new();
    if let Ok(value) = HeaderValue::from_str(&value) {
        headers.insert(AUTHORIZATION, value);
    }
    headers
}

/// Plain http is for the hosts a developer's machine allows.
fn first_base(http: &SafeClient, shop: &OldShop) -> String {
    let plain = format!("http://{}", shop.typed());
    match http.check_https(&plain) {
        Ok(_) => plain,
        Err(_) => format!("https://{}", shop.typed()),
    }
}

fn unreachable(e: FetchError, at: &str) -> ReadError {
    match e {
        FetchError::NotHttps => ReadError::Stop(note("https_required", at)),
        FetchError::TooLarge(_) => ReadError::Invalid(note("answer_unclear", at)),
        FetchError::Request(_) | FetchError::Status(_) => {
            ReadError::Stop(note("shop_no_answer", at))
        }
        FetchError::InvalidUrl | FetchError::Blocked(_) | FetchError::OtherOrigin => {
            ReadError::Stop(note("invalid_address", at))
        }
    }
}

fn json(body: &[u8]) -> Option<Value> {
    let start = body.iter().position(|b| matches!(b, b'{' | b'['))?;
    let before = &body[..start];
    let is_noise = |b: &u8| b.is_ascii_whitespace() || b"\xEF\xBB\xBF".contains(b);
    if !before.iter().all(is_noise) {
        return None;
    }
    serde_json::from_slice(&body[start..]).ok()
}

impl Site {
    /// Shops live with `www.` or without it: a redirect to the other spelling is followed by
    /// asking there anew, one to another shop is not.
    pub(super) async fn open(
        http: &SafeClient,
        shop: &OldShop,
        key: (&str, &str),
        login: Option<(&str, &str)>,
    ) -> Result<(Self, Vec<Value>), ReadError> {
        const PROBE: &str = "/wc/v3/settings/general";
        let speaks = |answer: &Answer| {
            json(&answer.body).is_some_and(|v| v.is_array() || v.get("code").is_some())
        };
        let opened = Instant::now();
        let mut base = first_base(http, shop);
        for _ in 0..MAX_SPELLINGS {
            let client = |headers| {
                let client = http.keyed(&base, headers);
                client.map_err(|e| unreachable(e, &shop.typed()))
            };
            let mut site = Self {
                shop: client(basic(key.0, key.1))?,
                content: client(login.map_or_else(HeaderMap::new, |(u, p)| basic(u, p)))?,
                name: shop.typed(),
                signed_in: login.is_some(),
                by_query: false,
                opened,
                received: AtomicU64::new(0),
            };
            let first = site.answer(Api::Shop, PROBE, "").await?;
            if speaks(&first) {
                let general = site.list_of(Api::Shop, &first, SETTINGS)?.0;
                return Ok((site, general));
            }
            if let Some(to) = site.leads_to(&first) {
                let there = OldShop::parse(&to).filter(|there| there.address() == shop.address());
                if there.is_none() {
                    let to = to.split_once("://").map_or(to.as_str(), |(_, to)| to);
                    return Err(ReadError::Stop(note("moved_address", to)));
                }
                base = to;
                continue;
            }
            site.by_query = true;
            let second = site.answer(Api::Shop, PROBE, "").await?;
            if speaks(&second) {
                let general = site.list_of(Api::Shop, &second, SETTINGS)?.0;
                return Ok((site, general));
            }
            return Err(site.refusal(Api::Shop, &first, SETTINGS));
        }
        Err(ReadError::Blocked("redirects without an end".into()))
    }

    pub(super) fn address(&self) -> &str {
        self.shop.base().as_str()
    }

    async fn answer(&self, api: Api, route: &str, query: &str) -> Result<Answer, ReadError> {
        let client = match api {
            Api::Shop => &self.shop,
            Api::Content => &self.content,
        };
        let path = match (self.by_query, query) {
            (true, _) => format!("?rest_route={route}&{query}"),
            (false, "") => format!("wp-json{route}"),
            (false, _) => format!("wp-json{route}?{query}"),
        };
        let path = path.trim_end_matches('&');
        if self.opened.elapsed() >= MAX_TIME {
            return Err(ReadError::Invalid(note(
                "answer_unclear",
                self.name.as_str(),
            )));
        }
        let left = MAX_BYTES.saturating_sub(self.received.load(Ordering::Relaxed));
        let limits = Limits {
            max_bytes: LIMITS.max_bytes.min(left),
            ..LIMITS
        };
        let answer = match client.get(path, limits).await {
            Err(FetchError::Request(_)) => {
                tokio::time::sleep(BREATH).await;
                client.get(path, limits).await
            }
            first => first,
        };
        let answer = answer.map_err(|e| unreachable(e, &self.name))?;
        self.received
            .fetch_add(answer.body.len() as u64, Ordering::Relaxed);
        Ok(answer)
    }

    fn data_of(
        &self,
        api: Api,
        answer: &Answer,
        what: &str,
    ) -> Result<(Value, Option<u64>), ReadError> {
        let total = answer.header("x-wp-total").and_then(|t| t.parse().ok());
        match json(&answer.body) {
            Some(v) if answer.status == 200 && v.get("code").is_none() => Ok((v, total)),
            _ => Err(self.refusal(api, answer, what)),
        }
    }

    fn list_of(
        &self,
        api: Api,
        answer: &Answer,
        what: &str,
    ) -> Result<(Vec<Value>, Option<u64>), ReadError> {
        match self.data_of(api, answer, what)? {
            (Value::Array(items), total) => Ok((items, total)),
            _ => Err(ReadError::Invalid(note("answer_unclear", what))),
        }
    }

    /// Without the shop's API nothing can be read; without the content's only pages are missing.
    fn refusal(&self, api: Api, answer: &Answer, what: &str) -> ReadError {
        let code = json(&answer.body).and_then(|v| text(&v, "code"));
        let code = code.as_deref().unwrap_or_default();
        let missing_right = ["cannot", "forbidden", "permission"]
            .iter()
            .any(|word| code.contains(word));
        let refused_login = code.starts_with("woocommerce_rest_")
            || matches!(
                code,
                "incorrect_password"
                    | "invalid_username"
                    | "invalid_email"
                    | "invalid_application_credentials"
            );
        let wait = answer.header("retry-after").is_some();
        let content = api == Api::Content;
        match answer.status {
            429 | 503 if answer.status == 429 || wait => {
                let now = Utc::now();
                let until = answer.retry_at(now);
                let until = until.unwrap_or(now + TimeDelta::minutes(1));
                ReadError::RetryAt(until.min(now + MAX_WAIT))
            }
            401 if refused_login && !content => ReadError::Credentials,
            401 if refused_login && self.signed_in => {
                ReadError::Invalid(note("login_refused", what))
            }
            401 | 403 if missing_right && !content && what == SETTINGS => {
                ReadError::Stop(note("key_of_wrong_user", what))
            }
            401 | 403 if missing_right && !content => {
                ReadError::Invalid(note("user_without_right", what))
            }
            // WordPress checks the asked statuses like a parameter, before the right to edit.
            400 if content && self.signed_in && code == "rest_invalid_param" => {
                ReadError::Invalid(note("login_without_right", what))
            }
            401 | 403 if missing_right && self.signed_in => {
                ReadError::Invalid(note("login_without_right", what))
            }
            404 if !content && what == SETTINGS => {
                ReadError::Stop(note("not_woocommerce", self.name.as_str()))
            }
            404 if !code.is_empty() && code != "rest_no_route" => {
                ReadError::Invalid(note("gone_there", what))
            }
            _ if content => ReadError::Invalid(note("content_blocked", what)),
            404 => ReadError::Invalid(note("answer_unclear", what)),
            200 => ReadError::Blocked("a web page came instead of data".into()),
            status => ReadError::Blocked(format!("answer {status}")),
        }
    }

    fn leads_to(&self, answer: &Answer) -> Option<String> {
        if !(300..400).contains(&answer.status) {
            return None;
        }
        let to = self.shop.base().join(answer.header("location")?).ok()?;
        let to = to.as_str();
        let end = ["/wp-json", "/wp-login.php", "?", "#"]
            .iter()
            .filter_map(|tail| to.find(tail))
            .min();
        let to = to[..end.unwrap_or(to.len())].trim_end_matches('/');
        (to != self.address().trim_end_matches('/')).then(|| to.to_owned())
    }

    pub(super) async fn rows(
        &self,
        api: Api,
        route: &str,
        query: &str,
        what: &str,
    ) -> Result<(Vec<Value>, Option<u64>), ReadError> {
        self.list_of(api, &self.answer(api, route, query).await?, what)
    }

    pub(super) async fn object(
        &self,
        api: Api,
        route: &str,
        what: &str,
    ) -> Result<Value, ReadError> {
        let answer = self.answer(api, route, "").await?;
        Ok(self.data_of(api, &answer, what)?.0)
    }

    pub(super) async fn every(
        &self,
        api: Api,
        route: &str,
        query: &str,
        what: &str,
    ) -> Result<Vec<Value>, ReadError> {
        for _ in 0..3 {
            let (mut items, mut seen, mut before) = (Vec::new(), HashSet::new(), None);
            for page in 1..=MAX_PAGES_AT_ONCE {
                let query = format!("{query}&per_page={PAGE}&page={page}");
                let query = query.trim_start_matches('&');
                let (rows, total) = self.rows(api, route, query, what).await?;
                if page > 1 && total != before {
                    break;
                }
                let ends = match total {
                    Some(total) => page * PAGE >= total,
                    None => (rows.len() as u64) < PAGE,
                };
                before = total;
                items.extend(rows.into_iter().filter(|v| match id(v, "id") {
                    Some(id) => seen.insert(id),
                    None => true,
                }));
                if ends {
                    return Ok(items);
                }
            }
        }
        Err(ReadError::Invalid(note("shop_keeps_changing", what)))
    }

    /// The next `size` entities by id. Each window starts on the last entity of the one before:
    /// when that is not there, something before it was deleted and we look back.
    pub(super) async fn window(
        &self,
        api: Api,
        (route, query, what): (&str, &str, &str),
        size: u64,
        after: Option<&str>,
    ) -> Result<Window, ReadError> {
        let number = |v: &Value| id(v, "id").and_then(|id| id.parse::<u64>().ok());
        let (offset, last) = after
            .and_then(|a| a.split_once(':'))
            .and_then(|(offset, last)| Some((offset.parse().ok()?, last.parse().ok()?)))
            .unwrap_or((0u64, 0u64));
        if offset > MAX_ENTITIES {
            return Err(ReadError::Invalid(note("answer_unclear", what)));
        }
        let start = offset.saturating_sub(1);
        let mut from = start;
        let mut found: BTreeMap<u64, Value> = BTreeMap::new();
        let (mut total, mut received) = (None, 0);
        loop {
            let query = format!("{query}&per_page={size}&offset={from}&orderby=id&order=asc");
            let (rows, all) = self
                .rows(api, route, query.trim_start_matches('&'), what)
                .await?;
            if from == start {
                (total, received) = (all, rows.len() as u64);
            }
            let first = rows.iter().find_map(number);
            found.extend(rows.into_iter().filter_map(|v| Some((number(&v)?, v))));
            if from == 0 || first.is_some_and(|first| first <= last) {
                break;
            }
            from = from.saturating_sub(size);
        }
        let ends = match total {
            Some(total) => start + size >= total,
            None => received < size,
        };
        let newest = found.keys().next_back().copied().unwrap_or(0).max(last);
        Ok(Window {
            items: found
                .into_iter()
                .filter(|(id, _)| *id > last)
                .map(|(_, v)| v)
                .collect(),
            total,
            next: (!ends).then(|| format!("{}:{newest}", start + size)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_shop_that_answers_slowly_is_not_read_for_ever() {
        let http = SafeClient::new(["localhost".to_owned()]).unwrap();
        let client = || http.keyed("http://localhost:1", HeaderMap::new()).unwrap();
        let site = Site {
            shop: client(),
            content: client(),
            name: "localhost".into(),
            signed_in: false,
            by_query: false,
            opened: Instant::now().checked_sub(MAX_TIME).unwrap(),
            received: AtomicU64::new(0),
        };
        let read = site.every(Api::Shop, "/wc/v3/taxes", "", "taxes").await;
        assert!(matches!(read, Err(ReadError::Invalid(why)) if why.code == "answer_unclear"));
    }

    #[test]
    fn json_may_follow_a_byte_order_mark_but_not_a_web_page() {
        assert!(json(b"\xEF\xBB\xBF\n[1]").is_some());
        assert!(json(b"<html>{\"a\":1}").is_none());
    }
}
