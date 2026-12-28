//! The exchange with Ecomail against a stateful stand-in that follows the public description of
//! API v2. Nothing here was compared with Ecomail itself.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use chrono::{DateTime, Duration, SecondsFormat, Utc};
use commerce::consent::{self, ConsentPurpose, Subject};
use commerce::marketing::ecomail::exchange::sync;
use commerce::marketing::ecomail::{
    self, Ecomail, EcomailCheckResult, EcomailProblem, EcomailRemoval, EcomailState, EcomailUpdate,
};
use commerce::marketing::subscribers::{self, Status};
use commerce::notifications::{self, SuppressionReason};
use commerce::privacy::{self, ErasureRequest};
use commerce::storefront;
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::tenant_tx;
use platform::mail::Stream;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::catalog::ACTOR;
use testkit::storefront::{Shop, shop};
use tokio::sync::Notify;
use uuid::Uuid;

use crate::marketing::{confirm_token, subscribed, urls};

const KEY: &str = "ecomail-key-never-shown-7f3a";
const OTHER_ACCOUNT: &str = "the-key-of-another-account-9b1c";
const LIST: i64 = 7;
const OTHER_LIST: i64 = 8;

const SUBSCRIBED: i16 = 1;
const UNSUBSCRIBED: i16 = 2;
const SOFT_BOUNCE: i16 = 3;
const HARD_BOUNCE: i16 = 4;
const COMPLAINT: i16 = 5;

#[derive(Clone, Copy, PartialEq)]
enum Trouble {
    /// Does what was asked, but the answer never arrives.
    LosesAnswer,
    Down,
    Busy,
}

#[derive(Clone)]
struct Contact {
    status: i16,
    left_at: Option<DateTime<Utc>>,
    language: Option<String>,
}

type Contacts = BTreeMap<(i64, String), Contact>;

/// Holds the answer to one call until the test lets it go.
#[derive(Clone)]
struct Gate {
    call: &'static str,
    reached: Arc<Notify>,
    go: Arc<Notify>,
}

impl Gate {
    async fn reached(&self) {
        let limit = std::time::Duration::from_secs(10);
        let reached = tokio::time::timeout(limit, self.reached.notified()).await;
        reached.unwrap_or_else(|_| panic!("{} was never called", self.call));
    }
}

#[derive(Default)]
struct Data {
    contacts: Contacts,
    other_account: Contacts,
    gates: VecDeque<Gate>,
    revoked: Vec<&'static str>,
    calls: Vec<String>,
    /// Trouble of the next writes, or of the next calls of any kind.
    writes: VecDeque<Trouble>,
    any: VecDeque<Trouble>,
    refuses: Vec<String>,
    wrong_key: bool,
    slow: bool,
}

#[derive(Clone, Default)]
struct StandIn(Arc<Mutex<Data>>);

fn error(status: StatusCode) -> Response {
    (status, Json(json!({ "errors": ["in English"] }))).into_response()
}

fn trouble(t: Trouble) -> Response {
    match t {
        Trouble::Busy => {
            let status = StatusCode::TOO_MANY_REQUESTS;
            (status, [("retry-after", "120")], "Too Many Attempts.").into_response()
        }
        _ => error(StatusCode::BAD_GATEWAY),
    }
}

fn dated(list: i64, email: &str, c: &Contact) -> Value {
    let left = c
        .left_at
        .map(|at| at.to_rfc3339_opts(SecondsFormat::Micros, true));
    json!({"list_id": list, "email": email, "status": c.status, "unsubscribed_at": left})
}

impl StandIn {
    fn gate(&self, call: &'static str) -> Gate {
        let (reached, go) = (Arc::default(), Arc::default());
        let gate = Gate { call, reached, go };
        self.data().gates.push_back(gate.clone());
        gate
    }

    async fn start(&self) -> Ecomail {
        let router = axum::Router::new()
            .route("/lists", get(lists))
            .route("/search", post(search))
            .route("/lists/{list}/subscriber/{email}", get(read))
            .route("/lists/{list}/subscribers", get(page))
            .route("/lists/{list}/subscribe", post(subscribe))
            .route("/lists/{list}/unsubscribe", delete(unsubscribe))
            .route("/subscribers/{email}/delete", delete(erase))
            .with_state(self.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let callback = "https://api.shop.example/webhooks/ecomail".parse().unwrap();
        let secrets = SecretBox::new(&[7; 32]);
        Ecomail::new(&url.parse().unwrap(), Some(&callback), secrets).unwrap()
    }

    fn data(&self) -> std::sync::MutexGuard<'_, Data> {
        self.0.lock().unwrap()
    }

    fn status(&self, email: &str) -> Option<i16> {
        let data = self.data();
        data.contacts.get(&(LIST, email.into())).map(|c| c.status)
    }

    fn languages(&self) -> Vec<(String, Option<String>)> {
        let data = self.data();
        let contacts = data.contacts.iter();
        contacts
            .map(|((_, email), c)| (email.clone(), c.language.clone()))
            .collect()
    }

    fn has(&self, email: &str, status: i16, left_at: Option<DateTime<Utc>>) {
        let contact = Contact {
            status,
            left_at,
            language: None,
        };
        let mut data = self.data();
        data.contacts.insert((LIST, email.into()), contact);
    }

    fn leaves(&self, email: &str) {
        self.has(email, UNSUBSCRIBED, Some(Utc::now()));
    }

    fn calls(&self) -> Vec<String> {
        std::mem::take(&mut self.data().calls)
    }

    fn writes(&self) -> Vec<String> {
        let mut calls = self.calls();
        calls.retain(|c| !c.contains("GET "));
        calls
    }

    async fn answer(
        &self,
        headers: &HeaderMap,
        call: String,
        act: impl FnOnce(&mut Data) -> Response,
    ) -> Response {
        if self.data().slow {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        let gate = {
            let mut data = self.data();
            let reached = data.gates.front().is_some_and(|g| g.call == call);
            reached.then(|| data.gates.pop_front()).flatten()
        };
        if let Some(gate) = gate {
            gate.reached.notify_one();
            gate.go.notified().await;
        }
        let mut data = self.data();
        let write = !call.starts_with("GET ");
        let key = headers["key"].to_str().unwrap();
        let other = key == OTHER_ACCOUNT;
        data.calls.push(format!(
            "{}{call}",
            if other { "other account: " } else { "" }
        ));
        if data.wrong_key || data.revoked.contains(&key) || !(other || key == KEY) {
            return error(StatusCode::UNAUTHORIZED);
        }
        let act = |data: &mut Data| {
            let Data {
                contacts,
                other_account,
                ..
            } = data;
            if other {
                std::mem::swap(contacts, other_account);
            }
            let answer = act(data);
            if other {
                std::mem::swap(&mut data.contacts, &mut data.other_account);
            }
            answer
        };
        let next = data.any.pop_front();
        let next = next.or_else(|| write.then(|| data.writes.pop_front()).flatten());
        match next {
            Some(t @ (Trouble::Down | Trouble::Busy)) => trouble(t),
            Some(t) => {
                act(&mut data);
                trouble(t)
            }
            None => act(&mut data),
        }
    }
}

async fn lists(State(s): State<StandIn>, headers: HeaderMap) -> Response {
    let all = json!([{"id": LIST, "name": "Newsletter"}, {"id": OTHER_LIST, "name": "B2B"}]);
    s.answer(&headers, "GET lists".into(), |_| Json(all).into_response())
        .await
}

async fn read(
    State(s): State<StandIn>,
    headers: HeaderMap,
    Path((list, email)): Path<(i64, String)>,
) -> Response {
    let call = format!("GET {email}");
    s.answer(&headers, call, |data| {
        let found = data.contacts.get(&(list, email.clone()));
        found.map_or_else(
            || error(StatusCode::NOT_FOUND),
            |c| {
                let found = json!({"list_id": list, "email": email, "status": c.status});
                Json(json!({ "subscriber": found })).into_response()
            },
        )
    })
    .await
}

async fn search(
    State(s): State<StandIn>,
    headers: HeaderMap,
    Json(asked): Json<Value>,
) -> Response {
    let email = asked["query"].as_str().unwrap().to_owned();
    s.answer(&headers, format!("GET date of {email}"), |data| {
        let found = data.contacts.iter().filter(|((_, e), _)| *e == email);
        let rows: Vec<_> = found.map(|((l, e), c)| dated(*l, e, c)).collect();
        Json(rows).into_response()
    })
    .await
}

/// The number of contacts on a page is Ecomail's choice; here it is always two.
async fn page(
    State(s): State<StandIn>,
    headers: HeaderMap,
    Path(list): Path<i64>,
    Query(q): Query<BTreeMap<String, String>>,
) -> Response {
    let (status, page) = (q["status"].clone(), q["page"].parse::<usize>().unwrap());
    let call = format!("GET {status} {page}");
    s.answer(&headers, call, |data| {
        let wanted: &[i16] = match status.as_str() {
            "unsubscribed" => &[UNSUBSCRIBED],
            "bounced" => &[SOFT_BOUNCE, HARD_BOUNCE],
            "complained" => &[COMPLAINT],
            other => panic!("asked for {other}"),
        };
        let found = data.contacts.iter();
        let found = found.filter(|((l, _), c)| *l == list && wanted.contains(&c.status));
        let rows: Vec<_> = found.map(|((_, email), c)| dated(list, email, c)).collect();
        let total = rows.len();
        let mut shown: Vec<_> = rows.into_iter().skip((page - 1) * 2).take(2).collect();
        shown.push(json!({"email": null, "status": wanted[0], "unsubscribed_at": "yesterday"}));
        let body = json!({"current_page": page, "data": shown, "per_page": 2, "total": total});
        Json(body).into_response()
    })
    .await
}

async fn subscribe(
    State(s): State<StandIn>,
    headers: HeaderMap,
    Path(list): Path<i64>,
    Json(asked): Json<Value>,
) -> Response {
    let email = asked["subscriber_data"]["email"].as_str().unwrap();
    let email = email.to_owned();
    let again = asked["resubscribe"].as_bool().unwrap();
    let call = format!("POST {email}{}", if again { " again" } else { "" });
    s.answer(&headers, call, |data| {
        assert_eq!(asked["trigger_autoresponders"], false);
        assert_eq!(asked["skip_confirmation"], true);
        assert_eq!(asked["subscriber_data"].get("status"), None);
        if data.refuses.contains(&email) {
            return error(StatusCode::UNPROCESSABLE_ENTITY);
        }
        let language = asked["subscriber_data"]["custom_fields"]["LANGUAGE"].as_str();
        let known = data.contacts.entry((list, email.clone()));
        let contact = known.or_insert(Contact {
            status: SUBSCRIBED,
            left_at: None,
            language: None,
        });
        contact.language = language.map(str::to_owned);
        if contact.status == UNSUBSCRIBED && again {
            contact.status = SUBSCRIBED;
        }
        Json(json!({"id": 1, "email": email, "already_subscribed": true})).into_response()
    })
    .await
}

async fn unsubscribe(
    State(s): State<StandIn>,
    headers: HeaderMap,
    Path(list): Path<i64>,
    Json(asked): Json<Value>,
) -> Response {
    let email = asked["email"].as_str().unwrap().to_owned();
    s.answer(&headers, format!("DELETE {email}"), |data| {
        if data.refuses.contains(&email) {
            return error(StatusCode::UNPROCESSABLE_ENTITY);
        }
        let Some(contact) = data.contacts.get_mut(&(list, email.clone())) else {
            return error(StatusCode::NOT_FOUND);
        };
        contact.status = UNSUBSCRIBED;
        contact.left_at = Some(Utc::now());
        Json(dated(list, &email, contact)).into_response()
    })
    .await
}

async fn erase(
    State(s): State<StandIn>,
    headers: HeaderMap,
    Path(email): Path<String>,
) -> Response {
    s.answer(&headers, format!("ERASE {email}"), |data| {
        if data.refuses.contains(&email) {
            return error(StatusCode::UNPROCESSABLE_ENTITY);
        }
        data.contacts.retain(|(_, e), _| *e != email);
        Json(json!({ "deleted": true })).into_response()
    })
    .await
}

struct T {
    db: PgPool,
    shop: Shop,
    at: StandIn,
    ecomail: Ecomail,
}

impl T {
    async fn new(owner: &PgPool, slug: &str) -> Self {
        let db = testkit::runtime_pool(owner, 6).await;
        let shop = shop(&db, slug).await;
        let at = StandIn::default();
        let ecomail = at.start().await;
        Self {
            db,
            shop,
            at,
            ecomail,
        }
    }

    async fn connected(owner: &PgPool, slug: &str) -> Self {
        let t = Self::new(owner, slug).await;
        t.save(Some(KEY), Some(LIST), Some(true)).await.unwrap();
        t.at.calls();
        t
    }

    async fn save(
        &self,
        key: Option<&str>,
        list_id: Option<i64>,
        enabled: Option<bool>,
    ) -> Result<(), Error> {
        let key = key.map(str::to_owned);
        let input = EcomailUpdate {
            key,
            list_id,
            enabled,
        };
        ecomail::update(&self.db, &self.ecomail, self.shop.tenant, ACTOR, &input).await
    }

    async fn end(&self, now: bool) {
        let mut tx = tenant_tx(&self.db, self.shop.tenant).await.unwrap();
        ecomail::end(&mut tx, ACTOR, now).await.unwrap();
        tx.commit().await.unwrap();
    }

    /// What is left to do by hand: who, what, and the last characters of the key.
    async fn by_hand(&self) -> Vec<(String, EcomailRemoval, String)> {
        let left = self.state().await.by_hand.into_iter();
        left.map(|r| (r.email, r.what, r.key_hint)).collect()
    }

    async fn count(&self, sql: &'static str) -> i64 {
        let mut tx = tenant_tx(&self.db, self.shop.tenant).await.unwrap();
        sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
    }

    async fn sync(&self) {
        sync(&self.db, &self.ecomail, self.shop.tenant)
            .await
            .unwrap();
    }

    async fn state(&self) -> EcomailState {
        let mut tx = tenant_tx(&self.db, self.shop.tenant).await.unwrap();
        ecomail::state(&mut tx, Some(&self.ecomail), true)
            .await
            .unwrap()
    }

    /// The next read of everybody who left, and the end of any wait.
    async fn an_hour_later(&self) {
        self.sql(
            "UPDATE ecomail_connections SET read_at = read_at - interval '1 hour', wait_until = NULL",
        )
        .await;
        self.sync().await;
    }

    async fn sql(&self, sql: &'static str) {
        let mut tx = tenant_tx(&self.db, self.shop.tenant).await.unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn leaves(&self, id: Uuid) {
        let mut tx = tenant_tx(&self.db, self.shop.tenant).await.unwrap();
        subscribers::unsubscribe(&mut tx, id, "unsubscribe", None)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn local(&self, id: Uuid) -> Status {
        let mut tx = tenant_tx(&self.db, self.shop.tenant).await.unwrap();
        subscribers::get(&mut tx, id).await.unwrap().status
    }

    async fn granted(&self, email: &str) -> bool {
        let mut tx = tenant_tx(&self.db, self.shop.tenant).await.unwrap();
        let subject = Subject::Email(email.into());
        consent::current(&mut tx, &subject, ConsentPurpose::EmailMarketing)
            .await
            .unwrap()
    }

    async fn hint(&self, email: &str, status: &str) {
        let url = self.state().await.callback_url.unwrap();
        let secret = url.rsplit('/').next().unwrap().to_owned();
        self.hint_at(&secret, email, status).await;
    }

    async fn hint_at(&self, secret: &str, email: &str, status: &str) {
        let body = json!({"payload": {"email": email, "status": status, "listId": LIST}});
        let body = body.to_string();
        ecomail::hint(&self.db, self.shop.tenant, secret, body.as_bytes())
            .await
            .unwrap();
    }

    async fn erase(&self, email: &str) {
        let mut tx = tenant_tx(&self.db, self.shop.tenant).await.unwrap();
        let request = ErasureRequest {
            email: email.into(),
            confirm_email: email.into(),
        };
        privacy::erase(&mut tx, ACTOR, &request).await.unwrap();
        tx.commit().await.unwrap();
    }

    /// Returns when `n` sessions wait for a lock.
    async fn locked_out(&self, n: i64) {
        let waiting = "SELECT count(*) FROM pg_stat_activity
                       WHERE datname = current_database() AND wait_event_type = 'Lock'";
        let reached = async {
            let mut tx = self.db.begin().await.unwrap();
            // Only the role that opened the sessions sees what they wait for.
            sqlx::query("SET LOCAL ROLE NONE")
                .execute(&mut *tx)
                .await
                .unwrap();
            while sqlx::query_scalar::<_, i64>(waiting)
                .fetch_one(&mut *tx)
                .await
                .unwrap()
                != n
            {
                sqlx::query("SELECT pg_stat_clear_snapshot(), pg_sleep(0.01)")
                    .execute(&mut *tx)
                    .await
                    .unwrap();
            }
        };
        let reached = tokio::time::timeout(std::time::Duration::from_secs(10), reached).await;
        reached.unwrap_or_else(|_| panic!("never {n} waiting"));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_confirmed_subscribers_are_sent_with_their_language(db: PgPool) {
    let t = T::connected(&db, "eco-sent").await;
    subscribed(&t.db, &t.shop, "jana@example.com").await;
    let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    let slovak = storefront::context(&mut tx, &urls(), t.shop.sk, Some("sk"), Utc::now())
        .await
        .unwrap();
    drop(tx);
    let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    for email in ["pending@example.com", "zuzana@example.com"] {
        subscribers::subscribe(&mut tx, &slovak, email, None, "form")
            .await
            .unwrap();
    }
    sqlx::query(
        "INSERT INTO customers (tenant_id, email, locale) VALUES ($1, 'buyer@example.com', 'cs')",
    )
    .bind(t.shop.tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let token = confirm_token(&t.db, t.shop.tenant, "zuzana@example.com").await;
    let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    subscribers::confirm(&mut tx, &token, None).await.unwrap();
    tx.commit().await.unwrap();
    subscribed(&t.db, &t.shop, "blocked@example.com").await;
    let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    let manual = SuppressionReason::Manual;
    notifications::suppress(&mut tx, "blocked@example.com", manual, None)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    assert_eq!(t.state().await.waiting, 3);
    t.sync().await;
    assert_eq!(
        t.at.languages(),
        [("jana@example.com", "cs"), ("zuzana@example.com", "sk")]
            .map(|(email, language)| (email.to_owned(), Some(language.to_owned())))
    );
    let state = t.state().await;
    assert_eq!((state.sent, state.waiting, state.problem), (2, 0, None));
    assert!(state.worked_at.is_some());

    t.at.calls();
    t.sync().await;
    assert_eq!(t.at.calls(), [""; 0], "nothing changed, so nobody is asked");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_key_is_asked_about_stored_sealed_and_never_shown(db: PgPool) {
    let t = T::new(&db, "eco-key").await;
    assert_eq!(t.state().await, EcomailState::default());
    let field = |e: Error| match e {
        Error::Field { field, .. } => field,
        other => panic!("{other:?}"),
    };
    let refused = t.save(Some("not-the-right-key"), None, None).await;
    assert_eq!(field(refused.unwrap_err()), "key");
    assert_eq!(t.state().await, EcomailState::default());

    t.save(Some(KEY), None, None).await.unwrap();
    let on = t.save(None, None, Some(true)).await;
    assert!(
        matches!(on, Err(Error::Conflict { code, .. }) if code == "ecomail_list_not_chosen"),
        "{on:?}"
    );
    let unknown = t.save(None, Some(99), None).await;
    assert_eq!(field(unknown.unwrap_err()), "list_id");
    t.save(None, Some(LIST), Some(true)).await.unwrap();

    let state = t.state().await;
    assert_eq!(state.key_hint.as_deref(), Some("7f3a"));
    assert_eq!(state.list.as_ref().unwrap().name, "Newsletter");
    assert!(state.enabled);
    assert!(!serde_json::to_string(&state).unwrap().contains(KEY));
    let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    let for_staff = ecomail::state(&mut tx, Some(&t.ecomail), false).await;
    assert_eq!(for_staff.unwrap().callback_url, None);
    let stored: String = sqlx::query_scalar(
        "SELECT (SELECT encode(credentials, 'escape') || to_jsonb(a)::text FROM ecomail_connections a)
             || (SELECT string_agg(to_jsonb(l)::text, '') FROM audit_log l)",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    drop(tx);
    let url = state.callback_url.unwrap();
    let secret = url.rsplit('/').next().unwrap();
    assert!(!stored.contains(KEY) && !stored.contains(secret));

    let check = ecomail::check(&t.db, &t.ecomail, t.shop.tenant);
    let check = check.await.unwrap();
    assert_eq!(
        (check.result, check.lists.len()),
        (EcomailCheckResult::Passed, 2)
    );
    t.at.data().wrong_key = true;
    let check = ecomail::check(&t.db, &t.ecomail, t.shop.tenant).await;
    assert_eq!(check.unwrap().result, EcomailCheckResult::Refused);
}

#[sqlx::test(migrations = "../../migrations")]
async fn leaving_in_the_shop_reaches_ecomail_once(db: PgPool) {
    let t = T::connected(&db, "eco-out").await;
    let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
    let old = subscribed(&t.db, &t.shop, "old@example.com").await;
    t.leaves(old).await;
    t.at.has("old@example.com", SUBSCRIBED, None);
    t.sync().await;
    assert_eq!(t.at.status("old@example.com"), Some(UNSUBSCRIBED));
    t.leaves(jana).await;
    t.at.calls();
    t.sync().await;
    assert_eq!(t.at.status("jana@example.com"), Some(UNSUBSCRIBED));
    assert_eq!(t.at.writes(), ["DELETE jana@example.com"]);
    t.an_hour_later().await;
    assert_eq!(t.at.writes(), [""; 0]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn leaving_at_ecomail_ends_the_subscription_here(db: PgPool) {
    let t = T::connected(&db, "eco-in").await;
    let mut ids = BTreeMap::new();
    let emails = [
        "a@example.com",
        "b@example.com",
        "c@example.com",
        "bounced@example.com",
        "complained@example.com",
        "full@example.com",
        "stays@example.com",
    ];
    for email in emails {
        ids.insert(email, subscribed(&t.db, &t.shop, email).await);
    }
    t.sync().await;
    for email in ["a@example.com", "b@example.com", "c@example.com"] {
        t.at.leaves(email);
    }
    t.at.has("bounced@example.com", HARD_BOUNCE, None);
    t.at.has("complained@example.com", COMPLAINT, None);
    t.at.has("full@example.com", SOFT_BOUNCE, None);
    t.at.calls();
    t.an_hour_later().await;

    for (email, status) in [
        ("a@example.com", Status::Unsubscribed),
        ("b@example.com", Status::Unsubscribed),
        ("c@example.com", Status::Unsubscribed),
        ("bounced@example.com", Status::Bounced),
        ("complained@example.com", Status::Complained),
        ("full@example.com", Status::Subscribed),
        ("stays@example.com", Status::Subscribed),
    ] {
        assert_eq!(t.local(ids[email]).await, status, "{email}");
    }
    assert!(!t.granted("c@example.com").await);
    assert!(!t.granted("complained@example.com").await);
    let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    let mail = Stream::Transactional;
    let orders = notifications::is_suppressed(&mut tx, "bounced@example.com", mail).await;
    assert!(!orders.unwrap(), "only the newsletter stops");
    drop(tx);
    t.sync().await;
    assert_eq!(t.at.writes(), [""; 0], "what Ecomail said is not sent back");
}

#[sqlx::test(migrations = "../../migrations")]
async fn who_left_ecomail_before_the_first_exchange_is_not_brought_back(db: PgPool) {
    let t = T::connected(&db, "eco-first").await;
    let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
    t.at.leaves("jana@example.com");
    t.sync().await;
    assert_eq!(t.at.status("jana@example.com"), Some(UNSUBSCRIBED));
    assert_eq!(t.local(jana).await, Status::Unsubscribed);
}

#[sqlx::test(migrations = "../../migrations")]
async fn subscribed_at_ecomail_is_no_consent_here(db: PgPool) {
    let t = T::connected(&db, "eco-consent").await;
    let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
    t.sync().await;
    t.leaves(jana).await;
    t.sync().await;
    t.at.has("jana@example.com", SUBSCRIBED, None);
    t.at.has("stranger@example.com", SUBSCRIBED, None);
    t.hint("jana@example.com", "SUBSCRIBED").await;
    t.hint("stranger@example.com", "SUBSCRIBED").await;
    t.an_hour_later().await;
    assert_eq!(t.local(jana).await, Status::Unsubscribed);
    assert!(!t.granted("jana@example.com").await);
    let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    let known: i64 = sqlx::query_scalar("SELECT count(*) FROM subscribers")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(known, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_lost_answer_sends_nobody_twice_and_brings_nobody_back(db: PgPool) {
    let t = T::connected(&db, "eco-lost").await;
    let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
    t.at.data().writes.push_back(Trouble::LosesAnswer);
    t.sync().await;
    let state = t.state().await;
    assert_eq!(state.problem, Some(EcomailProblem::Unreachable));
    assert_eq!((state.sent, state.waiting), (0, 1));
    t.at.leaves("jana@example.com");
    t.an_hour_later().await;
    assert_eq!(t.at.status("jana@example.com"), Some(UNSUBSCRIBED));
    assert_eq!(t.local(jana).await, Status::Unsubscribed);
    assert_eq!(t.state().await.problem, None);

    let petr = subscribed(&t.db, &t.shop, "petr@example.com").await;
    t.sync().await;
    t.leaves(petr).await;
    t.at.data().writes.push_back(Trouble::LosesAnswer);
    t.sync().await;
    assert_eq!(t.at.status("petr@example.com"), Some(UNSUBSCRIBED));
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(
        subscribed(&t.db, &t.shop, "petr@example.com").await,
        petr,
        "a new confirmation, later than the unsubscription"
    );
    t.an_hour_later().await;
    assert_eq!(t.local(petr).await, Status::Subscribed);
    assert_eq!(t.at.status("petr@example.com"), Some(SUBSCRIBED));
    assert!(!t.at.calls().contains(&"POST jana@example.com again".into()));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_is_only_a_reason_to_ask(db: PgPool) {
    let t = T::connected(&db, "eco-hint").await;
    let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
    t.sync().await;
    t.at.calls();
    t.hint("jana@example.com", "UNSUBSCRIBED").await;
    t.sync().await;
    assert_eq!(t.local(jana).await, Status::Subscribed, "Ecomail says no");
    assert_eq!(t.at.calls(), ["GET jana@example.com"]);

    t.at.leaves("jana@example.com");
    t.hint_at(&"0".repeat(64), "jana@example.com", "UNSUBSCRIBED")
        .await;
    t.sync().await;
    assert_eq!(t.at.calls(), [""; 0], "another secret");
    t.hint("Jana@Example.com", "UNSUBSCRIBED").await;
    t.sync().await;
    assert_eq!(t.local(jana).await, Status::Unsubscribed);
    for garbage in ["", "[]", "{\"payload\":{\"email\":7}}"] {
        let tenant = t.shop.tenant;
        ecomail::hint(&t.db, tenant, &"0".repeat(64), garbage.as_bytes())
            .await
            .unwrap();
    }

    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    subscribed(&t.db, &t.shop, "jana@example.com").await;
    t.sync().await;
    assert_eq!(t.at.status("jana@example.com"), Some(SUBSCRIBED));
    for _ in 0..2 {
        t.hint("jana@example.com", "UNSUBSCRIBED").await;
        t.sync().await;
    }
    assert_eq!(
        t.local(jana).await,
        Status::Subscribed,
        "the old message came late and twice"
    );
    t.at.leaves("jana@example.com");
    t.hint("jana@example.com", "SUBSCRIBED").await;
    t.sync().await;
    assert_eq!(t.local(jana).await, Status::Unsubscribed);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_erased_person_is_deleted_there_too(db: PgPool) {
    let t = T::connected(&db, "eco-erase").await;
    subscribed(&t.db, &t.shop, "jana@example.com").await;
    t.sync().await;
    let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    let held = privacy::access(&mut tx, ACTOR, "jana@example.com").await;
    assert_eq!(held.unwrap()["ecomail_contact"]["settled"], "in");
    drop(tx);
    t.at.has("other@example.com", SUBSCRIBED, None);
    t.erase("jana@example.com").await;
    t.erase("other@example.com").await;
    t.save(None, None, Some(false)).await.unwrap();
    t.sync().await;
    assert_eq!(t.state().await.erasures_waiting, 2, "switched off");
    t.save(None, None, Some(true)).await.unwrap();
    subscribed(&t.db, &t.shop, "jana@example.com").await;
    t.at.data().writes.push_back(Trouble::LosesAnswer);
    t.sync().await;
    t.sync().await;
    assert_eq!(t.at.status("other@example.com"), None);
    let calls = t.at.writes();
    let erased = calls.iter().rposition(|c| c == "ERASE jana@example.com");
    let sent = calls.iter().rposition(|c| c == "POST jana@example.com");
    assert!(erased < sent, "the new subscription comes after: {calls:?}");
    assert_eq!(t.at.status("jana@example.com"), Some(SUBSCRIBED));
    let state = t.state().await;
    assert_eq!((state.erasures_waiting, state.sent), (0, 1));
}

#[sqlx::test(migrations = "../../migrations")]
async fn it_waits_as_long_as_ecomail_asks(db: PgPool) {
    let t = T::connected(&db, "eco-busy").await;
    subscribed(&t.db, &t.shop, "jana@example.com").await;
    t.at.data().any.push_back(Trouble::Busy);
    t.sync().await;
    let state = t.state().await;
    assert_eq!(state.problem, Some(EcomailProblem::AskedToWait));
    let wait = state.wait_until.unwrap() - Utc::now();
    assert!(wait > Duration::seconds(100) && wait <= Duration::seconds(120));
    assert_eq!(t.at.calls().len(), 1);
    ecomail::check(&t.db, &t.ecomail, t.shop.tenant)
        .await
        .unwrap();
    t.at.calls();
    t.sync().await;
    assert_eq!(t.at.calls(), [""; 0]);
    let shops = "SELECT count(*) FROM platform.ecomail_shops()";
    let due: i64 = sqlx::query_scalar(shops).fetch_one(&t.db).await.unwrap();
    assert_eq!(due, 0);
    t.an_hour_later().await;
    assert_eq!(t.at.status("jana@example.com"), Some(SUBSCRIBED));

    t.at.data().wrong_key = true;
    t.an_hour_later().await;
    let state = t.state().await;
    assert_eq!(state.problem, Some(EcomailProblem::KeyRefused));
    assert!(state.worked_at.is_some() && state.wait_until.is_some());
}

#[sqlx::test(migrations = "../../migrations")]
async fn one_refused_or_failing_address_does_not_stop_the_others(db: PgPool) {
    let t = T::connected(&db, "eco-refused").await;
    for email in ["a@example.com", "b@example.com", "c@example.com"] {
        subscribed(&t.db, &t.shop, email).await;
    }
    t.at.data().refuses.push("a@example.com".into());
    t.at.data().writes.extend([Trouble::Down]);
    t.sync().await;
    t.sync().await;
    assert_eq!(t.at.status("b@example.com"), Some(SUBSCRIBED));
    assert_eq!(t.at.status("c@example.com"), Some(SUBSCRIBED));
    let state = t.state().await;
    assert_eq!((state.sent, state.waiting), (2, 0));
    assert_eq!(state.refused_total, 1);
    assert_eq!(state.refused[0].email, "a@example.com");
    t.at.calls();
    t.sync().await;
    assert_eq!(t.at.calls(), [""; 0], "tried again after a day");
    t.at.data().refuses.clear();
    t.sql("UPDATE ecomail_contacts SET refused_at = refused_at - interval '1 day'")
        .await;
    t.sync().await;
    let state = t.state().await;
    assert_eq!((state.sent, state.refused_total), (3, 0));
}

#[sqlx::test(migrations = "../../migrations")]
async fn leaving_after_a_lost_answer_still_reaches_ecomail(db: PgPool) {
    let t = T::connected(&db, "eco-lost-return").await;
    let email = "jana@example.com";
    let jana = subscribed(&t.db, &t.shop, email).await;
    t.sync().await;
    t.leaves(jana).await;
    t.sync().await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    subscribed(&t.db, &t.shop, email).await;
    t.at.data().writes.push_back(Trouble::LosesAnswer);
    t.sync().await;
    assert_eq!(t.at.status(email), Some(SUBSCRIBED));
    t.leaves(jana).await;
    t.sync().await;
    assert_eq!(t.at.status(email), Some(UNSUBSCRIBED));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_confirmation_later_than_the_departure_decides(db: PgPool) {
    let t = T::connected(&db, "eco-later").await;
    let email = "jana@example.com";
    let jana = subscribed(&t.db, &t.shop, email).await;
    t.sync().await;
    t.save(None, None, Some(false)).await.unwrap();
    t.leaves(jana).await;
    t.at.leaves(email);
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    subscribed(&t.db, &t.shop, email).await;
    t.save(None, None, Some(true)).await.unwrap();
    t.sync().await;
    assert_eq!(t.local(jana).await, Status::Subscribed);
    assert_eq!(t.at.status(email), Some(SUBSCRIBED));

    t.at.leaves(email);
    t.hint(email, "UNSUBSCRIBED").await;
    t.sync().await;
    assert_eq!(t.local(jana).await, Status::Unsubscribed, "and left again");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_bounce_or_complaint_there_blocks_our_newsletters_only(db: PgPool) {
    let t = T::connected(&db, "eco-block").await;
    for (email, status) in [
        ("bounced@example.com", HARD_BOUNCE),
        ("complained@example.com", COMPLAINT),
    ] {
        let id = subscribed(&t.db, &t.shop, email).await;
        t.sync().await;
        t.at.has(email, status, None);
        t.an_hour_later().await;

        let blocked = async |stream| {
            let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
            notifications::is_suppressed(&mut tx, email, stream)
                .await
                .unwrap()
        };
        assert!(blocked(Stream::Marketing).await, "{email}");
        assert!(!blocked(Stream::Transactional).await, "{email}");

        let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
        notifications::admin::remove_suppression(&mut tx, ACTOR, email)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        subscribed(&t.db, &t.shop, email).await;
        t.at.calls();
        t.sync().await;
        assert_eq!(t.at.writes(), [""; 0]);
        let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
        let reason = subscribers::may_receive(&mut tx, id).await.unwrap();
        drop(tx);
        assert!(reason.is_some(), "Ecomail still reports {email}");
        assert!(blocked(Stream::Marketing).await, "{email}");
    }
}

const SOON: std::time::Duration = std::time::Duration::from_secs(2);

fn code(result: Result<(), Error>) -> &'static str {
    match result {
        Err(Error::Conflict { code, .. }) => code,
        other => panic!("{other:?}"),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn switching_off_changes_nobody_and_two_exchanges_never_overlap(db: PgPool) {
    let t = T::connected(&db, "eco-off").await;
    let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
    let petr = subscribed(&t.db, &t.shop, "petr@example.com").await;
    t.at.data().slow = true;
    tokio::join!(t.sync(), t.sync());
    assert_eq!(t.at.writes().len(), 2);
    t.at.data().slow = false;
    t.save(None, None, Some(false)).await.unwrap();
    t.at.leaves("jana@example.com");
    t.hint("jana@example.com", "UNSUBSCRIBED").await;
    t.leaves(petr).await;
    t.at.calls();
    t.sync().await;
    assert_eq!(t.at.calls(), [""; 0]);
    assert_eq!(t.local(jana).await, Status::Subscribed);
    assert_eq!(t.at.status("petr@example.com"), Some(SUBSCRIBED));

    t.save(None, None, Some(true)).await.unwrap();
    t.sync().await;
    assert_eq!(t.local(jana).await, Status::Unsubscribed, "caught up");
    assert_eq!(t.at.status("petr@example.com"), Some(UNSUBSCRIBED));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_connection_keeps_its_key_and_its_list(db: PgPool) {
    let t = T::connected(&db, "eco-fixed").await;
    let other_key = t.save(Some(OTHER_ACCOUNT), None, None).await;
    assert_eq!(code(other_key), "ecomail_connected");
    let other_list = t.save(None, Some(OTHER_LIST), None).await;
    assert_eq!(code(other_list), "ecomail_list_chosen");
    t.save(None, Some(LIST), None).await.unwrap();
    let state = t.state().await;
    assert_eq!(state.key_hint.as_deref(), Some("7f3a"));
    assert_eq!((state.list.unwrap().id, state.enabled), (LIST, true));

    t.end(false).await;
    let state = t.state().await;
    assert!(state.connected && !state.enabled && state.ends_by.is_some());
    let on_again = t.save(None, None, Some(true)).await;
    assert_eq!(code(on_again), "ecomail_ending");
    let another = t.save(Some(OTHER_ACCOUNT), None, None).await;
    assert_eq!(code(another), "ecomail_ending");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_last_exchange_does_what_waits_and_sends_nobody_new(db: PgPool) {
    let t = T::connected(&db, "eco-last").await;
    let mut ids = BTreeMap::new();
    for name in ["left-there", "left-here", "erased", "stays"] {
        let email = format!("{name}@example.com");
        ids.insert(name, subscribed(&t.db, &t.shop, &email).await);
    }
    t.sync().await;
    t.at.leaves("left-there@example.com");
    t.leaves(ids["left-here"]).await;
    t.erase("erased@example.com").await;
    subscribed(&t.db, &t.shop, "new@example.com").await;
    t.end(false).await;
    t.end(false).await;
    t.sync().await;

    assert_eq!(t.local(ids["left-there"]).await, Status::Unsubscribed);
    assert_eq!(t.local(ids["stays"]).await, Status::Subscribed);
    assert_eq!(t.at.status("left-here@example.com"), Some(UNSUBSCRIBED));
    assert_eq!(t.at.status("erased@example.com"), None);
    assert_eq!(t.at.status("stays@example.com"), Some(SUBSCRIBED));
    assert_eq!(t.at.status("new@example.com"), None);
    assert_eq!(t.state().await, EcomailState::default());
    let kept = "SELECT (SELECT count(*) FROM ecomail_contacts)
                    + (SELECT count(*) FROM ecomail_removals)
                    + (SELECT count(*) FROM ecomail_connections WHERE credentials IS NOT NULL)";
    assert_eq!(t.count(kept).await, 0, "neither the key nor a contact");
    let ends = "SELECT count(*) FROM audit_log WHERE action = 'ecomail.removed'";
    assert_eq!(t.count(ends).await, 1);

    t.at.calls();
    t.sync().await;
    assert_eq!(t.at.calls(), [""; 0]);
    t.save(Some(OTHER_ACCOUNT), None, None).await.unwrap();
    let state = t.state().await;
    assert_eq!((state.enabled, state.list), (false, None));
    assert_eq!(t.at.calls(), ["other account: GET lists"]);
    t.sync().await;
    assert_eq!(t.at.calls(), [""; 0], "the merchant has not chosen a list");
    t.save(None, Some(OTHER_LIST), Some(true)).await.unwrap();
    t.sync().await;
    let data = t.at.data();
    let there: Vec<_> = data.other_account.keys().collect();
    let sent = ["new@example.com", "stays@example.com"];
    assert_eq!(
        there,
        [&(OTHER_LIST, sent[0].into()), &(OTHER_LIST, sent[1].into())]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn what_the_last_exchange_cannot_do_is_left_to_the_merchant(db: PgPool) {
    let t = T::connected(&db, "eco-refused-key").await;
    let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
    subscribed(&t.db, &t.shop, "petr@example.com").await;
    let never = subscribed(&t.db, &t.shop, "never-sent@example.com").await;
    t.leaves(never).await;
    t.at.data().refuses.push("never-sent@example.com".into());
    t.sync().await;
    t.leaves(jana).await;
    t.erase("petr@example.com").await;
    t.at.data().revoked.push(KEY);
    t.end(false).await;
    t.sync().await;

    let state = t.state().await;
    assert!(!state.connected);
    assert_eq!((state.erasures_waiting, state.by_hand_total), (0, 2));
    let hint = || "7f3a".to_owned();
    assert_eq!(
        t.by_hand().await,
        [
            ("petr@example.com".into(), EcomailRemoval::Delete, hint()),
            (
                "jana@example.com".into(),
                EcomailRemoval::Unsubscribe,
                hint()
            ),
        ]
    );
    for left in state.by_hand {
        assert_eq!(left.list.as_deref(), Some("Newsletter"));
        assert!(left.connected_to.unwrap() > left.connected_from);
        let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
        ecomail::done_by_hand(&mut tx, ACTOR, left.id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }
    assert_eq!(t.state().await, EcomailState::default());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_removal_ecomail_refuses_is_left_to_the_merchant(db: PgPool) {
    let t = T::connected(&db, "eco-refused-removal").await;
    let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
    subscribed(&t.db, &t.shop, "petr@example.com").await;
    t.sync().await;
    let refused = ["jana@example.com", "petr@example.com"].map(String::from);
    t.at.data().refuses.extend(refused);
    t.erase("petr@example.com").await;
    t.sync().await;
    let state = t.state().await;
    assert_eq!((state.erasures_waiting, state.by_hand_total), (0, 1));
    assert_eq!(state.by_hand[0].connected_to, None, "still connected");
    t.leaves(jana).await;
    t.end(false).await;
    t.sync().await;
    assert!(!t.state().await.connected);
    let left: Vec<_> = t.by_hand().await.into_iter().map(|r| (r.0, r.1)).collect();
    assert_eq!(
        left,
        [
            ("petr@example.com".into(), EcomailRemoval::Delete),
            ("jana@example.com".into(), EcomailRemoval::Unsubscribe),
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_last_exchange_is_given_up_after_fifteen_minutes(db: PgPool) {
    for (slug, trouble) in [("eco-down", Trouble::Down), ("eco-wait", Trouble::Busy)] {
        let t = T::connected(&db, slug).await;
        let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
        t.sync().await;
        t.leaves(jana).await;
        t.end(false).await;
        let patience = t.state().await.ends_by.unwrap() - Utc::now();
        assert!(patience > Duration::minutes(14) && patience <= Duration::minutes(15));
        t.at.data().any.extend([trouble; 2]);
        t.sync().await;
        let state = t.state().await;
        assert!(state.connected && state.problem.is_some(), "{state:?}");
        t.sql("UPDATE ecomail_connections SET end_by = now()").await;
        let shops = "SELECT count(*) FROM platform.ecomail_shops() s
                     WHERE s = current_setting('app.tenant_id')::uuid";
        assert_eq!(t.count(shops).await, 1);
        t.at.calls();
        t.sync().await;
        assert_eq!(t.at.calls(), [""; 0]);
        assert!(!t.state().await.connected);
        let left = t.by_hand().await;
        assert_eq!((left.len(), left[0].1), (1, EcomailRemoval::Unsubscribe));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn ending_now_leaves_what_waits_to_the_merchant(db: PgPool) {
    let t = T::connected(&db, "eco-now").await;
    let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
    t.sync().await;
    t.leaves(jana).await;
    t.end(false).await;
    t.end(true).await;
    assert!(!t.state().await.connected);
    assert_eq!(t.by_hand().await.len(), 1);
    t.at.calls();
    t.sync().await;
    assert_eq!(t.at.calls(), [""; 0]);

    t.save(Some(OTHER_ACCOUNT), Some(LIST), None).await.unwrap();
    t.end(false).await;
    assert!(!t.state().await.connected, "nobody was ever sent");
    t.erase("jana@example.com").await;
    assert_eq!(
        t.by_hand().await,
        [(
            "jana@example.com".into(),
            EcomailRemoval::Delete,
            "7f3a".into()
        )],
        "the erasure takes the place of the departure"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_erasure_reaches_only_the_connected_account_and_names_the_earlier_ones(db: PgPool) {
    let t = T::connected(&db, "eco-earlier").await;
    subscribed(&t.db, &t.shop, "jana@example.com").await;
    t.sync().await;
    t.end(false).await;
    t.sync().await;
    subscribed(&t.db, &t.shop, "petr@example.com").await;
    t.save(Some(OTHER_ACCOUNT), Some(LIST), Some(true))
        .await
        .unwrap();
    t.sync().await;
    assert_eq!(t.at.data().other_account.len(), 2);
    t.at.calls();
    t.erase("jana@example.com").await;
    t.erase("petr@example.com").await;
    t.sync().await;
    assert_eq!(
        t.at.writes(),
        [
            "other account: ERASE jana@example.com",
            "other account: ERASE petr@example.com"
        ]
    );
    assert_eq!(t.at.status("jana@example.com"), Some(SUBSCRIBED));
    assert_eq!(
        t.by_hand().await,
        [(
            "jana@example.com".into(),
            EcomailRemoval::Delete,
            "7f3a".into()
        )],
        "the other person came after the first connection had ended"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn no_subscription_starts_after_switching_off_leaving_or_ending(db: PgPool) {
    let t = T::connected(&db, "eco-meanwhile").await;
    let jana = subscribed(&t.db, &t.shop, "jana@example.com").await;
    let lookup = t.at.gate("GET jana@example.com");
    let switch_off = async {
        lookup.reached().await;
        t.save(None, None, Some(false)).await.unwrap();
        lookup.go.notify_one();
    };
    tokio::join!(t.sync(), switch_off);
    assert_eq!(t.at.writes(), [""; 0], "switched off");

    t.save(None, None, Some(true)).await.unwrap();
    let lookup = t.at.gate("GET jana@example.com");
    let leave = async {
        lookup.reached().await;
        t.leaves(jana).await;
        lookup.go.notify_one();
    };
    tokio::join!(t.sync(), leave);
    assert_eq!(t.at.writes(), [""; 0], "left the shop");

    subscribed(&t.db, &t.shop, "petr@example.com").await;
    let lookup = t.at.gate("GET petr@example.com");
    let end = async {
        lookup.reached().await;
        t.end(false).await;
        lookup.go.notify_one();
    };
    tokio::join!(t.sync(), end);
    t.sync().await;
    assert_eq!(t.at.writes(), [""; 0], "ended");
    assert!(!t.state().await.connected);
}

#[sqlx::test(migrations = "../../migrations")]
async fn nobody_waits_for_ecomail_and_the_next_run_takes_them_off(db: PgPool) {
    let t = T::connected(&db, "eco-no-wait").await;
    let petr = subscribed(&t.db, &t.shop, "petr@example.com").await;
    let send = t.at.gate("POST petr@example.com");
    let leave = async {
        send.reached().await;
        let left = tokio::time::timeout(SOON, t.leaves(petr)).await;
        send.go.notify_one();
        left.expect("the shopper waited for Ecomail");
    };
    tokio::join!(t.sync(), leave);
    t.sync().await;
    assert_eq!(t.at.status("petr@example.com"), Some(UNSUBSCRIBED));

    let eva = subscribed(&t.db, &t.shop, "eva@example.com").await;
    let send = t.at.gate("POST eva@example.com");
    let switch_off = async {
        send.reached().await;
        let off = tokio::time::timeout(SOON, t.save(None, None, Some(false))).await;
        send.go.notify_one();
        off.expect("the merchant waited for Ecomail").unwrap();
    };
    tokio::join!(t.sync(), switch_off);
    t.leaves(eva).await;
    t.save(None, None, Some(true)).await.unwrap();
    t.sync().await;
    assert_eq!(t.at.status("eva@example.com"), Some(UNSUBSCRIBED));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_contact_erased_during_a_run_is_not_written_back(db: PgPool) {
    let t = T::connected(&db, "eco-erase-run").await;
    let contacts = "SELECT count(*) FROM ecomail_contacts";
    let email = "jana@example.com";
    for call in ["GET jana@example.com", "POST jana@example.com"] {
        subscribed(&t.db, &t.shop, email).await;
        let gate = t.at.gate(call);
        let erase = async {
            gate.reached().await;
            let erased = tokio::time::timeout(SOON, t.erase(email)).await;
            gate.go.notify_one();
            erased.expect("the erasure waited for Ecomail");
        };
        tokio::join!(t.sync(), erase);
        assert_eq!(t.count(contacts).await, 0, "{call}");
        t.sync().await;
        assert_eq!(t.at.status(email), None, "{call}");
    }

    for email in ["a@example.com", "b@example.com"] {
        subscribed(&t.db, &t.shop, email).await;
    }
    let first = t.at.gate("GET a@example.com");
    let erase = async {
        first.reached().await;
        let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
        let email = String::from("b@example.com");
        let request = ErasureRequest {
            confirm_email: email.clone(),
            email,
        };
        privacy::erase(&mut tx, ACTOR, &request).await.unwrap();
        first.go.notify_one();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        tx.commit().await.unwrap();
    };
    tokio::join!(t.sync(), erase);
    assert_eq!(t.count(contacts).await, 1, "only the person who stays");
    assert_eq!(t.at.status("b@example.com"), None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_erasure_while_the_connection_ends_is_never_lost(db: PgPool) {
    for (slug, now) in [("eco-race-now", true), ("eco-race-last", false)] {
        let t = T::connected(&db, slug).await;
        let email = "jana@example.com";
        subscribed(&t.db, &t.shop, email).await;
        t.sync().await;
        let request = ErasureRequest {
            email: email.into(),
            confirm_email: email.into(),
        };
        let mut erasing = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
        privacy::erase(&mut erasing, ACTOR, &request).await.unwrap();
        let commit = async {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            erasing.commit().await.unwrap();
        };
        tokio::join!(t.end(now), commit);
        t.sync().await;
        assert!(!t.state().await.connected);
        let done = t.at.status(email).is_none();
        assert_eq!((done, t.by_hand().await.len()), (!now, usize::from(now)));
    }

    let t = T::connected(&db, "eco-race-other").await;
    let email = "jana@example.com";
    subscribed(&t.db, &t.shop, email).await;
    t.sync().await;
    let mut ending = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    ecomail::end(&mut ending, ACTOR, true).await.unwrap();
    let commit = async {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        ending.commit().await.unwrap();
    };
    tokio::join!(t.erase(email), commit);
    assert_eq!(t.by_hand().await.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn our_own_bounce_at_the_same_moment_does_not_lock_it_out(db: PgPool) {
    let t = T::connected(&db, "eco-locks").await;
    let email = "jana@example.com";
    let jana = subscribed(&t.db, &t.shop, email).await;
    t.at.has(email, HARD_BOUNCE, None);
    t.sql("UPDATE ecomail_connections SET read_at = now()")
        .await;
    let looked = t.at.gate("GET jana@example.com");
    let ours = async {
        looked.reached().await;
        let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
        let bounce = SuppressionReason::Bounce;
        notifications::suppress(&mut tx, email, bounce, None)
            .await
            .unwrap();
        looked.go.notify_one();
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        subscribers::mark_undeliverable(&mut tx, email, Status::Bounced)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    tokio::join!(t.sync(), ours);
    assert_eq!(t.local(jana).await, Status::Bounced);
    let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    let orders = notifications::is_suppressed(&mut tx, email, Stream::Transactional).await;
    assert!(orders.unwrap(), "our own bounce is the stricter reason");
}

#[sqlx::test(migrations = "../../migrations")]
async fn who_confirms_again_during_the_last_exchange_is_not_sent(db: PgPool) {
    let t = T::connected(&db, "eco-last-again").await;
    let email = "jana@example.com";
    for on_the_list in [None, Some(UNSUBSCRIBED)] {
        let jana = subscribed(&t.db, &t.shop, email).await;
        if let Some(status) = on_the_list {
            t.at.has(email, status, Some(Utc::now() - Duration::days(1)));
        }
        t.leaves(jana).await;
        t.end(false).await;
        t.sql("UPDATE ecomail_connections SET read_at = now()")
            .await;
        let lookup = t.at.gate("GET jana@example.com");
        let confirm = async {
            lookup.reached().await;
            subscribed(&t.db, &t.shop, email).await;
            lookup.go.notify_one();
        };
        tokio::join!(t.sync(), confirm);
        assert_eq!(t.local(jana).await, Status::Subscribed);
        assert_eq!(t.at.writes(), [""; 0]);
        assert_eq!(t.at.status(email), on_the_list);
        assert!(!t.state().await.connected);
        assert_eq!(t.by_hand().await, []);
        t.leaves(jana).await;
        t.save(Some(KEY), Some(LIST), Some(true)).await.unwrap();
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn who_left_before_the_first_exchange_is_left_to_the_merchant(db: PgPool) {
    let email = "jana@example.com";
    for slug in ["eco-first-now", "eco-first-key", "eco-first-late"] {
        let t = T::connected(&db, slug).await;
        let jana = subscribed(&t.db, &t.shop, email).await;
        t.at.has(email, SUBSCRIBED, None);
        t.leaves(jana).await;
        t.end(false).await;
        assert_eq!(t.state().await.waiting, 1, "{slug}");
        match slug {
            "eco-first-now" => t.end(true).await,
            "eco-first-key" => t.at.data().revoked.push(KEY),
            _ => {
                t.at.data().any.push_back(Trouble::Down);
                t.sync().await;
                t.sql("UPDATE ecomail_connections SET end_by = now()").await;
            }
        }
        t.sync().await;
        assert!(!t.state().await.connected, "{slug}");
        let entry = |what| [(email.to_owned(), what, "7f3a".to_owned())];
        assert_eq!(
            t.by_hand().await,
            entry(EcomailRemoval::Unsubscribe),
            "{slug}"
        );
        let shown = t.state().await.by_hand[0].id;
        if slug == "eco-first-now" {
            t.sql("UPDATE subscribers SET confirmed_at = NULL").await;
        }
        t.erase(email).await;
        assert_eq!(t.by_hand().await, entry(EcomailRemoval::Delete), "{slug}");
        let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
        let done = ecomail::done_by_hand(&mut tx, ACTOR, shown).await;
        assert!(matches!(done, Err(Error::NotFound)), "{slug}: {done:?}");
    }

    let t = T::new(&db, "eco-never-on").await;
    let jana = subscribed(&t.db, &t.shop, email).await;
    t.leaves(jana).await;
    t.save(Some(KEY), Some(LIST), None).await.unwrap();
    t.erase("petr@example.com").await;
    t.end(false).await;
    assert_eq!(t.state().await.waiting, 0, "nobody was ever sent");
    t.end(true).await;
    let left = t.by_hand().await;
    assert_eq!((left.len(), left[0].1), (1, EcomailRemoval::Delete));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_bounce_during_an_erasure_does_not_keep_the_address(db: PgPool) {
    let email = "jana@example.com";
    for (slug, call) in [
        ("eco-bounce-page", "GET bounced 1"),
        ("eco-bounce-one", "GET jana@example.com"),
    ] {
        let t = T::connected(&db, slug).await;
        subscribed(&t.db, &t.shop, email).await;
        t.at.has(email, HARD_BOUNCE, None);
        if slug == "eco-bounce-one" {
            t.sql("UPDATE ecomail_connections SET read_at = now()")
                .await;
        }
        let answer = t.at.gate(call);
        let erase = async {
            answer.reached().await;
            let mut tx = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
            let request = ErasureRequest {
                email: email.into(),
                confirm_email: email.into(),
            };
            privacy::erase(&mut tx, ACTOR, &request).await.unwrap();
            answer.go.notify_one();
            t.locked_out(1).await;
            tx.commit().await.unwrap();
        };
        tokio::join!(t.sync(), erase);
        let blocked = "SELECT count(*) FROM email_suppressions";
        assert_eq!(t.count(blocked).await, 0, "{call}");
        t.sync().await;
        assert_eq!(t.at.status(email), None, "{call}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_page_of_departures_and_an_erasure_do_not_lock_each_other_out(db: PgPool) {
    let t = T::connected(&db, "eco-page-erase").await;
    let email = "jana@example.com";
    subscribed(&t.db, &t.shop, email).await;
    t.sync().await;
    t.at.leaves(email);
    t.sql("UPDATE ecomail_connections SET read_at = NULL").await;
    let mut other = tenant_tx(&t.db, t.shop.tenant).await.unwrap();
    sqlx::query("SELECT 1 FROM ecomail_contacts FOR UPDATE")
        .execute(&mut *other)
        .await
        .unwrap();
    let erase = async {
        t.locked_out(1).await;
        t.erase(email).await;
    };
    let let_go = async {
        t.locked_out(2).await;
        other.commit().await.unwrap();
    };
    tokio::join!(t.sync(), erase, let_go);
    t.sync().await;
    assert_eq!(t.at.status(email), None);
    assert_eq!(t.count("SELECT count(*) FROM subscribers").await, 0);
}
