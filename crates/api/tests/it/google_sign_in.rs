//! Customers signing in with Google, from the form to the session, as the edge calls it. The threat
//! table is in docs/decisions/google-sign-in.md; every line of it has a test here or in the edge.

use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;
use crate::google_stand_in::{Answer, Asked, Google, Key, Person, Trouble};

const GOOGLE: &str = "/storefront/v1/customer/google";
const START: &str = "/storefront/v1/customer/google/start";
const FINISH: &str = "/storefront/v1/customer/google/finish";
const CONSUME: &str = "/storefront/v1/customer/magic-link/consume";
const SWITCH: &str = "/admin/v1/customer-sign-in";
const SIGN_IN_PAGE: &str = "http://shop.accounts.localhost:8080/google/return";

const JANA: Person = Person {
    sub: "110169484474386276334",
    email: "jana@example.test",
};

struct Ctx {
    s: api::AppState,
    google: Google,
    shop: Shop,
    other: Shop,
    runtime: PgPool,
    owner: PgPool,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "shop").await;
    let other = testkit::storefront::shop(&runtime, "other").await;
    testkit::staff(&runtime, shop.tenant, "boss", "admin").await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    let google = Google::start().await;
    let mut s = state(runtime.clone(), &jwks, Duration::from_secs(30));
    s.google = Some(Arc::new(google.client()));
    Ctx {
        s,
        google,
        shop,
        other,
        runtime,
        owner: db,
        _jwks: jwks,
    }
}

struct Browser<'a> {
    c: &'a Ctx,
    shop: &'a Shop,
    market: Uuid,
    ip: String,
    google: Option<String>,
    session: Option<String>,
}

struct Finished {
    outcome: String,
    redirect: String,
}

impl Ctx {
    fn browser(&self) -> Browser<'_> {
        self.browser_at(&self.shop, self.shop.cz)
    }

    fn browser_at<'a>(&'a self, shop: &'a Shop, market: Uuid) -> Browser<'a> {
        Browser {
            c: self,
            shop,
            market,
            ip: "203.0.113.7".into(),
            google: None,
            session: None,
        }
    }

    async fn sql(&self, sql: &'static str) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn count(&self, sql: &'static str) -> i64 {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
    }

    async fn mails(&self) -> i64 {
        self.count("SELECT count(*) FROM email_messages WHERE template = 'magic_link'")
            .await
    }

    /// Tables of any shop that hold Google's number of Jana.
    async fn tables_naming_jana(&self) -> Vec<String> {
        sqlx::query_scalar(
            "SELECT t.table_name::text FROM information_schema.tables t
             WHERE t.table_schema IN ('public', 'queue') AND t.table_type = 'BASE TABLE'
               AND query_to_xml(format('SELECT 1 FROM %I.%I x WHERE x::text LIKE %L',
                                       t.table_schema, t.table_name, '%' || $1 || '%'),
                                true, true, '')::text LIKE '%<row%'
             ORDER BY 1",
        )
        .bind(JANA.sub)
        .fetch_all(&self.owner)
        .await
        .unwrap()
    }

    async fn connections(&self) -> i64 {
        self.count("SELECT count(*) FROM customer_identities").await
    }

    async fn returns(&self, path: &str) -> String {
        let (status, _, res) = Call::get(path).send_text(&self.s).await;
        assert_eq!(status, StatusCode::SEE_OTHER, "{path}");
        assert_eq!(res.headers()["cache-control"], "no-store");
        assert_eq!(res.headers()["referrer-policy"], "no-referrer");
        res.headers()["location"].to_str().unwrap().to_owned()
    }

    async fn staff(&self, who: &str, call: Call<'_>) -> (StatusCode, Value) {
        let token = sign(&claims(who));
        let (status, body, _) = call
            .tenant(self.shop.tenant)
            .token(&token)
            .send(&self.s)
            .await;
        (status, body)
    }
}

fn code_in(location: &str) -> Option<String> {
    let url = reqwest::Url::parse(location).unwrap();
    let code = url.query_pairs().find(|(k, _)| k == "code")?.1.into_owned();
    Some(code)
}

impl Browser<'_> {
    async fn call(&self, call: Call<'_>) -> (StatusCode, Value, axum::response::Response) {
        let mut call = call
            .header("x-storefront-token", self.shop.token.clone())
            .header("x-market", self.market.to_string())
            .header("x-shop-origin", self.shop.origin_of(self.market).as_str())
            .header("x-client-ip", self.ip.clone());
        if let Some(google) = &self.google {
            call = call.header("x-google-browser", google.clone());
        }
        if let Some(session) = &self.session {
            call = call.header("x-customer-session", session.clone());
        }
        call.send(&self.c.s).await
    }

    fn keeps(&mut self, res: &axum::response::Response) {
        let header = |name| {
            let value = res.headers().get(name)?;
            Some(value.to_str().unwrap().to_owned())
        };
        self.google = header("x-google-browser").or(self.google.take());
        self.session = header("x-session-token").or(self.session.take());
    }

    async fn available(&self) -> bool {
        let (status, body, res) = self.call(Call::get(GOOGLE)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(res.headers()["cache-control"], "no-store");
        body["available"].as_bool().unwrap()
    }

    async fn starts_for(&mut self, redirect: Option<&str>) -> String {
        let (status, body, res) = self
            .call(Call::post(START, json!({ "redirect": redirect })))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(res.headers()["cache-control"], "no-store");
        self.keeps(&res);
        body["url"].as_str().unwrap().to_owned()
    }

    async fn starts(&mut self) -> String {
        self.starts_for(None).await
    }

    async fn finishes(&mut self, location: &str) -> Finished {
        let (status, body, res) = self
            .call(Call::post(FINISH, json!({ "code": code_in(location) })))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let signed_in = res.headers().contains_key("x-session-token");
        assert_eq!(signed_in, body["outcome"] == "signed_in");
        self.keeps(&res);
        Finished {
            outcome: body["outcome"].as_str().unwrap().into(),
            redirect: body["redirect"].as_str().unwrap().into(),
        }
    }

    async fn signs_in_as(&mut self, person: &Person) -> Finished {
        let url = self.starts().await;
        let answer = self.c.google.agrees(&url, person);
        let back = self.c.returns(&answer.path()).await;
        self.finishes(&back).await
    }

    async fn signs_nobody_in(&mut self, answer: &str, why: &str) {
        let back = self.c.returns(answer).await;
        assert!(code_in(&back).is_some(), "{why}: names its attempt");
        assert_eq!(self.finishes(&back).await.outcome, "failed", "{why}");
    }

    async fn link_sent_to(&self, email: &str) -> String {
        let mut tx = platform::db::tenant_tx(&self.c.runtime, self.shop.tenant)
            .await
            .unwrap();
        let text: String = sqlx::query_scalar(
            "SELECT body_text FROM email_messages WHERE template = 'magic_link' AND to_email = $1
             ORDER BY created_at DESC, id DESC LIMIT 1",
        )
        .bind(email)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let start = text.find("token=").unwrap() + "token=".len();
        text[start..start + 64].to_owned()
    }

    async fn opens(&mut self, link: &str) -> Value {
        let (status, body, res) = self
            .call(Call::post(CONSUME, json!({ "token": link })))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.keeps(&res);
        body
    }

    async fn confirms(&mut self, email: &str) -> Value {
        let link = self.link_sent_to(email).await;
        self.opens(&link).await
    }

    async fn signs_in_by_mail(&mut self, email: &str) -> Value {
        let ask = Call::post(
            "/storefront/v1/customer/magic-link",
            json!({ "email": email }),
        );
        assert_eq!(self.call(ask).await.0, StatusCode::ACCEPTED);
        self.confirms(email).await
    }

    async fn connects(&mut self, person: &Person) -> String {
        assert_eq!(self.signs_in_as(person).await.outcome, "confirm");
        let body = self.confirms(person.email).await;
        body["customer"]["id"].as_str().unwrap().to_owned()
    }

    async fn is_signed_in(&self) -> bool {
        let me = Call::get("/storefront/v1/customer/me");
        self.call(me).await.0 == StatusCode::OK
    }

    async fn me(&self) -> Value {
        let (status, body, _) = self.call(Call::get("/storefront/v1/customer/me")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_first_time_ends_in_an_email_and_then_google_signs_in(db: PgPool) {
    let c = setup(db).await;
    let mut browser = c.browser();
    assert!(browser.available().await);
    let first = browser.signs_in_as(&JANA).await;
    assert_eq!(
        (first.outcome.as_str(), first.redirect.as_str()),
        ("confirm", "/account")
    );
    assert_eq!(browser.session, None);
    assert_eq!(c.count("SELECT count(*) FROM customers").await, 0);
    assert_eq!(c.connections().await, 0);

    let body = browser.confirms(JANA.email).await;
    assert_eq!(body["customer"]["email"], JANA.email);
    assert_eq!(body["customer"]["google_connected"], true);
    assert_eq!(body["customer"]["recently_verified"], true);

    let mut later = c.browser();
    let moved = Person {
        email: "jana.novakova@example.test",
        ..JANA
    };
    let again = later.signs_in_as(&moved).await;
    assert_eq!(
        (again.outcome.as_str(), again.redirect.as_str()),
        ("signed_in", "/account")
    );
    assert_eq!(later.me().await["id"], body["customer"]["id"]);
    assert_eq!(later.me().await["email"], JANA.email);
    assert_eq!(c.mails().await, 1);
    assert_eq!(c.count("SELECT count(*) FROM customers").await, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_address_of_an_account_opens_nothing_until_its_mailbox_agrees(db: PgPool) {
    let c = setup(db).await;
    let mut owner = c.browser();
    let account = owner.signs_in_by_mail(JANA.email).await["customer"]["id"].clone();

    let mut browser = c.browser();
    let known = browser.signs_in_as(&JANA).await;
    let nobody = Person {
        sub: "2",
        email: "nobody@example.test",
    };
    let unknown = c.browser().signs_in_as(&nobody).await;
    assert_eq!(known.outcome, "confirm");
    assert_eq!(
        (known.outcome, known.redirect),
        (unknown.outcome, unknown.redirect),
        "no hint whether the account exists"
    );
    assert_eq!(browser.session, None);
    assert_eq!(c.connections().await, 0);

    let events = "SELECT count(*) FROM queue.outbox WHERE type = 'customer.email_verified'";
    let before: i64 = sqlx::query_scalar(events)
        .fetch_one(&c.owner)
        .await
        .unwrap();
    let confirmed = browser.confirms(JANA.email).await;
    assert_eq!(confirmed["customer"]["id"], account);
    let after: i64 = sqlx::query_scalar(events)
        .fetch_one(&c.owner)
        .await
        .unwrap();
    assert_eq!(after, before + 1, "guest orders join by the rules of today");

    let mut later = c.browser();
    assert_eq!(later.signs_in_as(&JANA).await.outcome, "signed_in");
    assert_eq!(later.me().await["id"], account);
    let unchanged: i64 = sqlx::query_scalar(events)
        .fetch_one(&c.owner)
        .await
        .unwrap();
    assert_eq!(unchanged, after, "Google proves no mailbox");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_confirmation_opened_elsewhere_signs_in_and_connects_nothing(db: PgPool) {
    let c = setup(db).await;
    let mut browser = c.browser();
    browser.signs_in_as(&JANA).await;
    let link = browser.link_sent_to(JANA.email).await;

    let mut phone = c.browser();
    let body = phone.opens(&link).await;
    assert_eq!(body["customer"]["google_connected"], false);
    assert_eq!(c.connections().await, 0);

    let mut stranger = c.browser();
    stranger.starts().await;
    stranger.signs_in_as(&JANA).await;
    let link = stranger.link_sent_to(JANA.email).await;
    let mut another_attempt = c.browser();
    another_attempt.starts().await;
    another_attempt.opens(&link).await;
    assert_eq!(c.connections().await, 0, "another browser's own attempt");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unverified_address_at_google_gets_no_mail(db: PgPool) {
    let c = setup(db).await;
    for verified in [json!(false), json!("false"), Value::Null] {
        let mut browser = c.browser();
        let url = browser.starts().await;
        let answer = c.google.answers(&url, &JANA, Key::A, |claims| {
            claims["email_verified"] = verified.clone();
        });
        let back = c.returns(&answer.path()).await;
        assert_eq!(
            browser.finishes(&back).await.outcome,
            "failed",
            "{verified}"
        );
    }
    assert_eq!(c.mails().await, 0);

    let mut browser = c.browser();
    let url = browser.starts().await;
    let answer = c.google.answers(&url, &JANA, Key::A, |claims| {
        claims["email_verified"] = json!("true");
    });
    let back = c.returns(&answer.path()).await;
    assert_eq!(browser.finishes(&back).await.outcome, "confirm");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_state_works_once_in_time_and_only_with_its_own_code(db: PgPool) {
    let c = setup(db).await;
    for unknown in ["", "x", &"0".repeat(96), &"é".repeat(48)] {
        let path = format!("/sign-in/google/return?state={unknown}&code=4%2Fx");
        let (status, page, res) = Call::get(&path).send_text(&c.s).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{unknown}");
        assert!(res.headers().get("location").is_none());
        assert!(page.contains("lang=\"sk\"") && page.contains("lang=\"en\""));
    }

    let mut browser = c.browser();
    let url = browser.starts().await;
    let answer = c.google.agrees(&url, &JANA);
    let first = c.returns(&answer.path()).await;
    assert!(code_in(&first).is_some());
    let exchanges = *c.google.exchanges.lock().unwrap();
    assert_eq!(c.returns(&answer.path()).await, SIGN_IN_PAGE, "repeated");
    assert_eq!(*c.google.exchanges.lock().unwrap(), exchanges);

    let url = browser.starts().await;
    c.sql("UPDATE customer_google_attempts SET expires_at = now() - interval '1 second'")
        .await;
    let answer = c.google.agrees(&url, &JANA);
    assert_eq!(c.returns(&answer.path()).await, SIGN_IN_PAGE, "expired");

    let mine = c.google.agrees(&browser.starts().await, &JANA);
    let theirs = c.google.agrees(&c.browser().starts().await, &JANA);
    let swapped = Answer {
        state: mine.state,
        code: theirs.code,
    };
    browser.signs_nobody_in(&swapped.path(), "swapped").await;
    assert_eq!(c.connections().await + c.mails().await, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_code_of_the_platform_works_once_in_the_browser_and_shop_it_is_for(db: PgPool) {
    let c = setup(db).await;
    let mut browser = c.browser();
    browser.connects(&JANA).await;

    let url = browser.starts_for(Some("/account/security")).await;
    let back = c.returns(&c.google.agrees(&url, &JANA).path()).await;

    let mut victim = c.browser();
    let forced = victim.finishes(&back).await;
    assert_eq!(
        (forced.outcome.as_str(), forced.redirect.as_str()),
        ("failed", "/account"),
        "a link forced on somebody signs nobody in"
    );
    victim.starts().await;
    assert_eq!(victim.finishes(&back).await.outcome, "failed");

    for (shop, market) in [(&c.shop, c.shop.sk), (&c.other, c.other.cz)] {
        let mut elsewhere = c.browser_at(shop, market);
        elsewhere.google.clone_from(&browser.google);
        assert_eq!(elsewhere.finishes(&back).await.outcome, "failed");
    }

    let done = browser.finishes(&back).await;
    assert_eq!(
        (done.outcome.as_str(), done.redirect.as_str()),
        ("signed_in", "/account/security")
    );
    let session = browser.session.take();
    assert_eq!(browser.finishes(&back).await.outcome, "failed", "repeated");
    assert_ne!(session, None);

    let url = browser.starts_for(Some("/account/security")).await;
    let back = c.returns(&c.google.agrees(&url, &JANA).path()).await;
    c.sql("UPDATE customer_google_attempts SET code_expires_at = now() - interval '1 second'")
        .await;
    let late = browser.finishes(&back).await;
    assert_eq!(
        (late.outcome.as_str(), late.redirect.as_str()),
        ("failed", "/account/security"),
        "the customer still goes on where they were"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_a_token_google_signed_for_this_attempt_counts(db: PgPool) {
    let c = setup(db).await;
    let mut browser = c.browser();
    browser.connects(&JANA).await;
    type Change = fn(&mut Value);
    let changes: [(&str, Change); 8] = [
        ("issuer", |t| t["iss"] = json!("https://attacker.example")),
        ("audience", |t| t["aud"] = json!("another-client")),
        ("two audiences", |t| {
            t["aud"] = json!([t["aud"], "another-client"]);
        }),
        ("expired", |t| t["exp"] = json!(now() - 120)),
        ("no expiry", |t| {
            t.as_object_mut().unwrap().remove("exp");
        }),
        ("another nonce", |t| t["nonce"] = json!("0".repeat(64))),
        ("no nonce", |t| {
            t.as_object_mut().unwrap().remove("nonce");
        }),
        ("no person", |t| t["sub"] = json!("")),
    ];
    for (what, change) in changes {
        let url = browser.starts().await;
        let answer = c.google.answers(&url, &JANA, Key::A, change);
        browser.signs_nobody_in(&answer.path(), what).await;
    }

    let url = browser.starts().await;
    let answer = c.google.answers(&url, &JANA, Key::B, |_| {});
    browser.signs_nobody_in(&answer.path(), "unknown key").await;

    let url = browser.starts().await;
    let claims = json!({
        "iss": c.google.issuer, "aud": "platform.apps.googleusercontent.com", "sub": JANA.sub,
        "nonce": Asked::parse(&c.google.issuer, &url).nonce, "exp": now() + 3600,
    });
    let mut header = jsonwebtoken::Header::new(jsonwebtoken::Algorithm::HS256);
    header.kid = Some("a".into());
    let secret = jsonwebtoken::EncodingKey::from_secret(b"google-secret");
    let forged = jsonwebtoken::encode(&header, &claims, &secret).unwrap();
    let answer = c.google.answers_with_token(&url, forged);
    browser.signs_nobody_in(&answer.path(), "HS256").await;

    let url = browser.starts().await;
    let mixed_up = format!(
        "{}&iss=https%3A%2F%2Fattacker.example",
        c.google.agrees(&url, &JANA).path()
    );
    browser
        .signs_nobody_in(&mixed_up, "iss of the answer")
        .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_key_change_at_google_needs_nobody(db: PgPool) {
    let c = setup(db).await;
    let mut browser = c.browser();
    browser.connects(&JANA).await;
    *c.google.published.lock().unwrap() = vec![Key::B];
    let url = browser.starts().await;
    let answer = c.google.answers(&url, &JANA, Key::B, |_| {});
    let back = c.returns(&answer.path()).await;
    assert_eq!(browser.finishes(&back).await.outcome, "signed_in");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refusal_or_an_outage_at_google_leads_back_to_the_sign_in_page(db: PgPool) {
    let c = setup(db).await;
    let mut browser = c.browser();
    let next = "/identify?state=0123456789abcdef&origin=http%3A%2F%2Fshop.localhost%3A8080";
    let asked = Asked::parse(&c.google.issuer, &browser.starts_for(Some(next)).await);
    let refusal = format!(
        "/sign-in/google/return?error=access_denied&state={}",
        asked.state
    );
    browser.starts_for(Some("/account")).await;
    let back = c.returns(&refusal).await;
    let finished = browser.finishes(&back).await;
    assert_eq!(
        (finished.outcome.as_str(), finished.redirect.as_str()),
        ("failed", next),
        "the checkout goes on"
    );
    assert_eq!(c.returns(&refusal).await, SIGN_IN_PAGE, "once");

    for trouble in [Trouble::Down, Trouble::Slow] {
        *c.google.trouble.lock().unwrap() = Trouble::None;
        let url = browser.starts().await;
        let answer = c.google.agrees(&url, &JANA);
        *c.google.trouble.lock().unwrap() = trouble;
        browser.signs_nobody_in(&answer.path(), "trouble").await;
    }

    let mut without_addresses = c.s.clone();
    without_addresses.google = Some(Arc::new(c.google.client()));
    let (status, body, _) = Call::post(START, json!({}))
        .header("x-storefront-token", c.shop.token.clone())
        .header("x-market", c.shop.cz.to_string())
        .send(&without_addresses)
        .await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn nobody_is_sent_to_a_foreign_address(db: PgPool) {
    let c = setup(db).await;
    let mut browser = c.browser();
    browser.connects(&JANA).await;
    for foreign in [
        "https://attacker.example",
        "//attacker.example",
        "/\\attacker.example",
        "javascript:alert(1)",
    ] {
        let url = browser.starts_for(Some(foreign)).await;
        let answer = format!(
            "{}&redirect=https%3A%2F%2Fattacker.example&origin=https%3A%2F%2Fattacker.example",
            c.google.agrees(&url, &JANA).path()
        );
        let back = c.returns(&answer).await;
        assert!(back.starts_with(&format!("{SIGN_IN_PAGE}?code=")), "{back}");
        assert_eq!(browser.finishes(&back).await.redirect, "/account");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn starting_and_mailing_are_limited(db: PgPool) {
    let c = setup(db).await;
    let mut browser = c.browser();
    for _ in 0..3 {
        assert_eq!(browser.signs_in_as(&JANA).await.outcome, "confirm");
    }
    assert_eq!(browser.signs_in_as(&JANA).await.outcome, "too_many");
    assert_eq!(c.mails().await, 3);

    for _ in 4..20 {
        browser.starts().await;
    }
    let (status, body, _) = browser.call(Call::post(START, json!({}))).await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    assert_eq!(body["code"], "too_many_attempts");
    let mut neighbour = c.browser();
    neighbour.ip = "203.0.113.8".into();
    neighbour.starts().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_connection_means_nothing_at_another_shop(db: PgPool) {
    let c = setup(db).await;
    c.browser().connects(&JANA).await;
    let mut elsewhere = c.browser_at(&c.other, c.other.cz);
    assert_eq!(elsewhere.signs_in_as(&JANA).await.outcome, "confirm");
    assert_eq!(elsewhere.session, None);
    let mut other_market = c.browser_at(&c.shop, c.shop.sk);
    assert_eq!(other_market.signs_in_as(&JANA).await.outcome, "signed_in");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_google_account_with_the_address_replaces_the_old_one(db: PgPool) {
    let c = setup(db).await;
    let mut by_mail = c.browser();
    by_mail.signs_in_by_mail(JANA.email).await;
    let mut browser = c.browser();
    let account = browser.connects(&JANA).await;
    assert!(by_mail.is_signed_in().await, "a first one ends nothing");
    let mut by_google = c.browser();
    assert_eq!(by_google.signs_in_as(&JANA).await.outcome, "signed_in");
    let mut neighbour = c.browser();
    neighbour.signs_in_by_mail("neighbour@example.test").await;
    c.sql("DELETE FROM customer_auth_attempts").await;

    let successor = Person { sub: "2", ..JANA };
    let mut new_owner = c.browser();
    assert_eq!(new_owner.connects(&successor).await, account);
    for before in [&by_mail, &browser, &by_google] {
        assert!(!before.is_signed_in().await, "opened before the change");
    }
    assert!(new_owner.is_signed_in().await && neighbour.is_signed_in().await);
    assert_eq!(c.connections().await, 1);
    assert_eq!(c.browser().signs_in_as(&JANA).await.outcome, "confirm");

    let mut moved = c.browser();
    let elsewhere = Person {
        email: "elsewhere@example.test",
        ..successor
    };
    let first = c.browser().signs_in_by_mail(elsewhere.email).await;
    assert_ne!(first["customer"]["id"], json!(account));
    assert_eq!(moved.signs_in_as(&elsewhere).await.outcome, "signed_in");
    assert_eq!(moved.me().await["id"], json!(account), "never relocated");
}

#[sqlx::test(migrations = "../../migrations")]
async fn google_is_no_fresh_proof_of_the_mailbox(db: PgPool) {
    let c = setup(db).await;
    c.browser().connects(&JANA).await;
    let mut browser = c.browser();
    browser.signs_in_as(&JANA).await;
    assert_eq!(browser.me().await["recently_verified"], false);
    let set = Call::post(
        "/storefront/v1/customer/password",
        json!({"new_password": "correct horse battery"}),
    );
    let (status, body, _) = browser.call(set).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::FORBIDDEN, Some("reauth_required"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_customer_removes_the_connection_and_the_email_link_stays(db: PgPool) {
    let c = setup(db).await;
    let mut stolen = c.browser();
    stolen.connects(&JANA).await;
    let mut browser = c.browser();
    browser.signs_in_as(&JANA).await;
    let (status, _, _) = c.browser().call(Call::delete(GOOGLE)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body, _) = browser.call(Call::delete(GOOGLE)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    assert_eq!(browser.me().await["google_connected"], false);
    let (status, _, _) = stolen.call(Call::get("/storefront/v1/customer/me")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "other devices sign out");
    assert_eq!(c.browser().signs_in_as(&JANA).await.outcome, "confirm");
    let body = c.browser().signs_in_by_mail(JANA.email).await;
    assert_eq!(body["customer"]["google_connected"], false);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_link_sent_before_the_removal_signs_in_and_connects_nothing(db: PgPool) {
    let c = setup(db).await;
    let mut browser = c.browser();
    assert_eq!(browser.signs_in_as(&JANA).await.outcome, "confirm");
    let first = browser.link_sent_to(JANA.email).await;
    assert_eq!(browser.signs_in_as(&JANA).await.outcome, "confirm");
    let second = browser.link_sent_to(JANA.email).await;
    assert_ne!(first, second);
    let body = browser.opens(&first).await;
    assert_eq!(body["customer"]["google_connected"], true);
    let (status, body, _) = browser.call(Call::delete(GOOGLE)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    let body = browser.opens(&second).await;
    assert_eq!(body["customer"]["google_connected"], false);
    assert_eq!(c.connections().await, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_export_names_the_connection_and_erasure_removes_it(db: PgPool) {
    let c = setup(db).await;
    let elsewhere = Person {
        email: "jana.novakova@example.test",
        ..JANA
    };
    assert_eq!(c.browser().signs_in_as(&elsewhere).await.outcome, "confirm");
    let mut browser = c.browser();
    browser.connects(&JANA).await;
    assert_eq!(browser.signs_in_as(&JANA).await.outcome, "signed_in");
    assert!(
        !c.tables_naming_jana()
            .await
            .contains(&"customer_google_attempts".to_owned()),
        "a finished attempt keeps no identity"
    );
    for pending in [&JANA, &elsewhere] {
        let url = browser.starts().await;
        c.returns(&c.google.agrees(&url, pending).path()).await;
    }

    let access = json!({ "email": JANA.email });
    let (status, doc) = c
        .staff("boss", Call::post("/admin/v1/privacy/access", access))
        .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(doc["sign_in_connections"][0]["issuer"], c.google.issuer);
    assert_eq!(doc["sign_in_connections"][0]["subject"], JANA.sub);

    let erase = json!({ "email": JANA.email, "confirm_email": JANA.email });
    let (status, report) = c
        .staff("boss", Call::post("/admin/v1/privacy/erasure", erase))
        .await;
    assert_eq!(status, StatusCode::OK, "{report}");
    assert_eq!(c.tables_naming_jana().await, Vec::<String>::new());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_confirmation_opened_after_google_was_switched_off_only_signs_in(db: PgPool) {
    let mut c = setup(db).await;
    let mut browser = c.browser();
    assert_eq!(browser.signs_in_as(&JANA).await.outcome, "confirm");
    let switch = |on: bool| Call::put(SWITCH, json!({ "google_enabled": on }));
    assert_eq!(c.staff("boss", switch(false)).await.0, StatusCode::OK);
    let body = browser.confirms(JANA.email).await;
    assert_eq!(body["customer"]["google_connected"], false, "the merchant");

    assert_eq!(c.staff("boss", switch(true)).await.0, StatusCode::OK);
    let mut browser = c.browser();
    assert_eq!(browser.signs_in_as(&JANA).await.outcome, "confirm");
    let mark = browser.google.take();
    c.s.google = None;
    let mut browser = c.browser();
    browser.google = mark;
    let body = browser.confirms(JANA.email).await;
    assert_eq!(body["customer"]["google_connected"], false, "the platform");
    assert_eq!(c.connections().await, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn asking_google_again_spoils_no_attempt_of_the_same_browser(db: PgPool) {
    let c = setup(db).await;
    let mut browser = c.browser();
    assert_eq!(browser.signs_in_as(&JANA).await.outcome, "confirm");
    let mark = browser.google.clone();
    let url = browser.starts_for(Some("/account/security")).await;
    assert_eq!(browser.google, mark);
    let body = browser.confirms(JANA.email).await;
    assert_eq!(body["customer"]["google_connected"], true);

    let second = c.returns(&c.google.agrees(&url, &JANA).path()).await;
    let url = browser.starts().await;
    let third = c.returns(&c.google.agrees(&url, &JANA).path()).await;
    let mut other = c.browser();
    other.starts().await;
    assert_ne!(other.google, mark);
    for (back, redirect) in [(&second, "/account/security"), (&third, "/account")] {
        assert_eq!(other.finishes(back).await.outcome, "failed");
        let done = browser.finishes(back).await;
        assert_eq!(
            (done.outcome.as_str(), done.redirect.as_str()),
            ("signed_in", redirect)
        );
        assert_eq!(browser.finishes(back).await.outcome, "failed", "once");
    }

    let mut made_up = c.browser();
    made_up.google = Some("0".repeat(64));
    made_up.starts().await;
    assert_ne!(made_up.google, Some("0".repeat(64)), "only marks we gave");
    c.sql("UPDATE customer_google_attempts SET created_at = now() - interval '31 minutes'")
        .await;
    browser.starts().await;
    assert_ne!(browser.google, mark, "as long as the cookie");
}

#[sqlx::test(migrations = "../../migrations")]
async fn without_the_platforms_client_or_the_merchants_will_there_is_no_google(db: PgPool) {
    let mut c = setup(db).await;
    c.browser().connects(&JANA).await;
    let (status, view) = c.staff("clerk", Call::get(SWITCH)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        view,
        json!({ "google_available": true, "google_enabled": true })
    );
    let off = json!({ "google_enabled": false });
    let (status, _) = c.staff("clerk", Call::put(SWITCH, off.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    let mut under_way = c.browser();
    let url = under_way.starts().await;
    let back = c.returns(&c.google.agrees(&url, &JANA).path()).await;
    let (status, view) = c.staff("boss", Call::put(SWITCH, off)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(view["google_enabled"], false);

    assert_eq!(under_way.finishes(&back).await.outcome, "failed");
    assert!(!c.browser().available().await);
    let (status, _, _) = c.browser().call(Call::post(START, json!({}))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let other = c.browser_at(&c.other, c.other.cz);
    assert!(other.available().await, "one shop's switch is its own");

    c.s.google = None;
    assert!(!c.browser_at(&c.other, c.other.cz).available().await);
    let (_, view) = c.staff("clerk", Call::get(SWITCH)).await;
    assert_eq!(view["google_available"], false);
    let (status, _, _) = Call::get("/sign-in/google/return?state=x").send(&c.s).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
