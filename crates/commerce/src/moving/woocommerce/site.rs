//! The two APIs of the old shop: WooCommerce's with the key, WordPress' with an application
//! password or without one.

use std::collections::{BTreeMap, HashSet};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use chrono::TimeDelta;
use platform::http::{Answer, FetchError, KeyedClient, Limits, SafeClient};
use reqwest::header::{AUTHORIZATION, HeaderMap, HeaderValue};
use serde_json::Value;

use super::answer::{id, text};
use super::note;
use crate::moving::reader::ReadError;
use crate::moving::record::At;

const LIMITS: Limits = Limits {
    max_bytes: 20 * 1024 * 1024,
    timeout: Duration::from_secs(45),
};
/// The most WordPress gives at once.
const PAGE: u64 = 100;
const MAX_ENTITIES: u64 = 1_000_000;
const MAX_PAGES_AT_ONCE: u64 = 100;
const SHOP: &str = "shop";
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
    pub signed_in: bool,
    /// `?rest_route=` instead of `wp-json/`, for a site without permalinks.
    by_query: bool,
    now: At,
}

/// A window of a list and where the next one starts.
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

/// The address of the site from what a person copies: a name alone, or a page of its admin.
fn address(typed: &str) -> String {
    let typed = typed.trim();
    let full = match typed.split_once("://") {
        Some(_) => typed.to_owned(),
        None => format!("https://{typed}"),
    };
    let end = ["/wp-admin", "/wp-login.php", "/wp-json", "?", "#"]
        .iter()
        .filter_map(|tail| full.find(tail))
        .min();
    full[..end.unwrap_or(full.len())].to_owned()
}

fn unreachable(e: FetchError) -> ReadError {
    match e {
        FetchError::NotHttps => ReadError::Invalid(note("https_required", None, "")),
        FetchError::InvalidUrl | FetchError::OtherOrigin => {
            ReadError::Invalid(note("invalid_address", None, ""))
        }
        e => ReadError::Blocked(e.to_string()),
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
    pub(super) async fn open(
        http: &SafeClient,
        typed: &str,
        key: (&str, &str),
        login: Option<(&str, &str)>,
        now: At,
    ) -> Result<Self, ReadError> {
        let address = address(typed);
        let client = |headers| http.keyed(&address, headers).map_err(unreachable);
        let mut site = Self {
            shop: client(basic(key.0.trim(), key.1.trim()))?,
            content: client(login.map_or_else(HeaderMap::new, |(user, password)| {
                basic(user.trim(), password.trim())
            }))?,
            signed_in: login.is_some(),
            by_query: false,
            now,
        };
        let probe = "/wc/v3/settings/general";
        let speaks = |answer: &Answer| {
            json(&answer.body).is_some_and(|v| v.is_array() || v.get("code").is_some())
        };
        let first = site.answer(Api::Shop, probe, "").await?;
        if speaks(&first) {
            return Ok(site);
        }
        site.by_query = true;
        if speaks(&site.answer(Api::Shop, probe, "").await?) {
            return Ok(site);
        }
        Err(site.refusal(&first, SHOP))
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
        client
            .get(path.trim_end_matches('&'), LIMITS)
            .await
            .map_err(unreachable)
    }

    async fn get(
        &self,
        api: Api,
        route: &str,
        query: &str,
        what: &str,
    ) -> Result<(Value, Option<u64>), ReadError> {
        let answer = self.answer(api, route, query).await?;
        let total = answer.header("x-wp-total").and_then(|t| t.parse().ok());
        match json(&answer.body) {
            Some(v) if answer.status == 200 && v.get("code").is_none() => Ok((v, total)),
            _ => Err(self.refusal(&answer, what)),
        }
    }

    /// What an answer without the data means. `what` is the right that is missing.
    fn refusal(&self, answer: &Answer, what: &str) -> ReadError {
        let json = json(&answer.body);
        let code = json.as_ref().and_then(|v| text(v, "code"));
        let code = code.as_deref().unwrap_or_default();
        let is_login = code.starts_with("woocommerce_rest_")
            || matches!(
                code,
                "incorrect_password"
                    | "invalid_username"
                    | "invalid_email"
                    | "invalid_application_credentials"
            );
        let is_right = ["cannot", "forbidden", "permission"]
            .iter()
            .any(|word| code.contains(word));
        match answer.status {
            300..=399 => self.moved(answer),
            401 if is_login => ReadError::Credentials,
            401 | 403 if is_right => ReadError::Scope(what.to_owned()),
            404 => {
                let missing = match code {
                    "" | "rest_no_route" if matches!(what, SHOP | SETTINGS) => "not_woocommerce",
                    "" | "rest_no_route" => "not_offered",
                    _ => "not_found",
                };
                ReadError::Invalid(note(missing, None, what))
            }
            429 | 503 if answer.status == 429 || answer.header("retry-after").is_some() => {
                let wait = answer
                    .retry_at(self.now)
                    .unwrap_or(self.now + TimeDelta::minutes(1));
                ReadError::RetryAt(wait.min(self.now + MAX_WAIT))
            }
            200 => ReadError::Blocked("a web page came instead of data".into()),
            status => ReadError::Blocked(format!("answer {status}")),
        }
    }

    /// The key is not sent on: the merchant gives the address the shop really has.
    fn moved(&self, answer: &Answer) -> ReadError {
        let target = answer
            .header("location")
            .and_then(|to| self.shop.base().join(to).ok())
            .map(|to| address(to.as_str()));
        match target {
            Some(to) if to.trim_end_matches('/') != self.address().trim_end_matches('/') => {
                ReadError::Invalid(note("moved_address", None, &to))
            }
            _ => ReadError::Blocked(format!("answer {}", answer.status)),
        }
    }

    /// One answer with a list, which its API does not split into pages when `query` is empty.
    pub(super) async fn rows(
        &self,
        api: Api,
        route: &str,
        query: &str,
        what: &str,
    ) -> Result<(Vec<Value>, Option<u64>), ReadError> {
        match self.get(api, route, query, what).await? {
            (Value::Array(items), total) => Ok((items, total)),
            _ => Err(ReadError::Invalid(note("unexpected_answer", None, what))),
        }
    }

    pub(super) async fn object(
        &self,
        api: Api,
        route: &str,
        what: &str,
    ) -> Result<Value, ReadError> {
        Ok(self.get(api, route, "", what).await?.0)
    }

    /// A whole list that is short enough to read at once; again from its start when it changes
    /// under our hands.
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
        Err(ReadError::Invalid(note("list_keeps_changing", None, what)))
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
            return Err(ReadError::Invalid(note("too_many", None, what)));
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

    #[test]
    fn the_address_is_taken_from_what_people_copy() {
        for (typed, address_of_it) in [
            ("obchod.example", "https://obchod.example"),
            (" https://obchod.example/ ", "https://obchod.example/"),
            (
                "https://obchod.example/wp-admin/admin.php?page=wc-settings",
                "https://obchod.example",
            ),
            (
                "https://firma.example/obchod/wp-json/",
                "https://firma.example/obchod",
            ),
        ] {
            assert_eq!(address(typed), address_of_it);
        }
    }

    #[test]
    fn json_may_follow_a_byte_order_mark_but_not_a_web_page() {
        assert!(json(b"\xEF\xBB\xBF\n[1]").is_some());
        assert!(json(b"<html>{\"a\":1}").is_none());
    }
}
