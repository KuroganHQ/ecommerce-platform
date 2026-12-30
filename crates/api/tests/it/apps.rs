use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use commerce::apps::installs::{UNINSTALL_NOTICE_JOB, send_notice};
use commerce::webhooks::{self, Attempt, signature};
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;

struct Ctx {
    s: api::AppState,
    owner_db: PgPool,
    db: PgPool,
    home: Uuid,
    shop: Uuid,
    _jwks: Jwks,
}

type Answer = (StatusCode, Value);

async fn setup(owner_db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let db = testkit::runtime_pool(&owner_db, 5).await;
    let (home, _) = testkit::tenant(&db, "developer").await;
    let (shop, _) = testkit::tenant(&db, "shop").await;
    testkit::staff(&db, home, "dev", "admin").await;
    testkit::staff(&db, shop, "merchant", "owner").await;
    testkit::staff(&db, shop, "employee", "staff").await;
    sqlx::query("INSERT INTO platform.platform_admins (user_id) VALUES ('root')")
        .execute(&owner_db)
        .await
        .unwrap();
    Ctx {
        s: state(db.clone(), &jwks, Duration::from_secs(30)),
        owner_db,
        db,
        home,
        shop,
        _jwks: jwks,
    }
}

fn draft(over: Value) -> Value {
    let mut app = json!({
        "name": "Order notes", "tagline": "Writes down every order",
        "description": "Reads each new order.\nNothing else.", "category": "orders",
        "website": "https://notes.example.com", "support_email": "help@notes.example.com",
        "privacy_url": "https://notes.example.com/privacy",
        "install_url": "https://notes.example.com/install?from=platform",
        "webhook_url": "https://notes.example.com/webhooks",
        "scopes": ["orders:read"], "events": ["order.created"],
    });
    for (field, value) in over.as_object().unwrap() {
        app[field] = value.clone();
    }
    app
}

struct App {
    id: String,
    slug: String,
    revision: String,
    client_secret: String,
    signing_secret: String,
}

fn code_in(url: &str) -> String {
    let (address, code) = url.split_once("&code=").unwrap();
    assert_eq!(address, "https://notes.example.com/install?from=platform");
    code.to_owned()
}

impl Ctx {
    async fn ask(&self, who: &str, shop: Uuid, call: Call<'_>) -> Answer {
        let token = sign(&claims(who));
        let (status, body, _) = call.token(&token).tenant(shop).send(&self.s).await;
        (status, body)
    }

    async fn dev(&self, call: Call<'_>) -> Answer {
        self.ask("dev", self.home, call).await
    }

    async fn merchant(&self, call: Call<'_>) -> Answer {
        self.ask("merchant", self.shop, call).await
    }

    async fn operator(&self, call: Call<'_>) -> Answer {
        let token = sign(&claims("root"));
        let (status, body, _) = call.token(&token).send(&self.s).await;
        (status, body)
    }

    async fn register(&self, over: Value) -> App {
        let (status, made) = self.dev(Call::post("/admin/v1/my-apps", draft(over))).await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        let text = |v: &Value| v.as_str().unwrap().to_owned();
        App {
            id: text(&made["app"]["id"]),
            slug: text(&made["app"]["slug"]),
            revision: text(&made["app"]["latest"]["id"]),
            client_secret: text(&made["client_secret"]),
            signing_secret: text(&made["signing_secret"]),
        }
    }

    async fn submit(&self, app: &App) -> Answer {
        let uri = format!("/admin/v1/my-apps/{}/submit", app.id);
        self.dev(Call::post(&uri, json!({}))).await
    }

    async fn decide(&self, app: &App, decision: Value) -> Answer {
        let uri = format!("/admin/v1/platform/apps/{}/decision", app.id);
        self.operator(Call::post(&uri, decision)).await
    }

    async fn list(&self, app: &App) {
        let (status, sent) = self.submit(app).await;
        assert_eq!(status, StatusCode::OK, "{sent}");
        let revision = &sent["latest"]["id"];
        let (status, body) = self
            .decide(app, json!({ "revision_id": revision, "list": true }))
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    async fn listed(&self, over: Value) -> App {
        let app = self.register(over).await;
        self.list(&app).await;
        app
    }

    async fn suspend(&self, app: &App, reason: Value) {
        let uri = format!("/admin/v1/platform/apps/{}/suspension", app.id);
        let (status, body) = self
            .operator(Call::put(&uri, json!({ "reason": reason })))
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }

    async fn agree(&self, app: &App, revision: &str) -> Answer {
        let uri = format!("/admin/v1/apps/{}/installation", app.slug);
        self.merchant(Call::post(&uri, json!({ "revision_id": revision })))
            .await
    }

    async fn code(&self, app: &App) -> String {
        let (status, next) = self.agree(app, &app.revision).await;
        assert_eq!(status, StatusCode::OK, "{next}");
        code_in(next["url"].as_str().unwrap())
    }

    async fn exchange(&self, app: &App, code: &str) -> Answer {
        let form = format!(
            "grant_type=authorization_code&client_id={}&client_secret={}&code={code}",
            app.id, app.client_secret
        );
        let (status, body, _) =
            Call::post_raw("/oauth/token", form, "application/x-www-form-urlencoded")
                .send(&self.s)
                .await;
        (status, body)
    }

    async fn key(&self, app: &App) -> String {
        let code = self.code(app).await;
        let (status, token) = self.exchange(app, &code).await;
        assert_eq!(status, StatusCode::OK, "{token}");
        assert_eq!(token["token_type"], "Bearer");
        assert_eq!(token["shop_id"], json!(self.shop));
        token["access_token"].as_str().unwrap().to_owned()
    }

    async fn with_key(&self, key: &str, uri: &str) -> StatusCode {
        Call::get(uri).token(key).send(&self.s).await.0
    }

    async fn page(&self, app: &App) -> Value {
        let uri = format!("/admin/v1/apps/{}", app.slug);
        self.merchant(Call::get(&uri)).await.1
    }

    async fn uninstall(&self, app: &App) -> StatusCode {
        let uri = format!("/admin/v1/apps/{}/installation", app.slug);
        self.merchant(Call::delete(&uri)).await.0
    }
}

fn code_of((status, body): &Answer) -> (u16, &str) {
    (status.as_u16(), body["code"].as_str().unwrap_or_default())
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_app_is_tried_at_home_and_reaches_other_shops_after_the_review(db: PgPool) {
    let c = setup(db).await;
    let app = c.register(json!({})).await;
    assert_eq!(app.slug, "order-notes");
    assert!(app.client_secret.starts_with("ecs_") && app.signing_secret.starts_with("whsec_"));
    let uri = format!("/admin/v1/apps/{}", app.slug);

    let (status, own) = c.dev(Call::get(&uri)).await;
    assert_eq!((status, &own["listed"]), (StatusCode::OK, &json!(false)));
    assert_eq!(c.merchant(Call::get(&uri)).await.0, StatusCode::NOT_FOUND);
    assert_eq!(c.agree(&app, &app.revision).await.0, StatusCode::NOT_FOUND);
    let install = format!("{uri}/installation");
    let tried = c
        .dev(Call::post(&install, json!({ "revision_id": app.revision })))
        .await;
    assert_eq!(tried.0, StatusCode::OK, "{}", tried.1);

    let (_, waiting) = c.operator(Call::get("/admin/v1/platform/apps")).await;
    assert_eq!(
        waiting["items"],
        json!([]),
        "a draft is nobody else's business"
    );
    c.submit(&app).await;
    assert_eq!(
        code_of(&c.submit(&app).await),
        (409, "app_already_submitted")
    );
    let (_, waiting) = c.operator(Call::get("/admin/v1/platform/apps")).await;
    assert_eq!(waiting["items"][0]["home_shop"], "developer");
    assert_eq!(
        waiting["items"][0]["waiting"]["scopes"],
        json!(["orders:read"])
    );

    let without = json!({ "revision_id": app.revision, "list": false });
    assert_eq!(
        code_of(&c.decide(&app, without).await),
        (422, "invalid_app_text")
    );
    let back = json!({ "revision_id": app.revision, "list": false, "reason": "No privacy policy" });
    assert_eq!(c.decide(&app, back).await.0, StatusCode::NO_CONTENT);
    let (_, mine) = c.dev(Call::get("/admin/v1/my-apps")).await;
    assert_eq!(mine["items"][0]["latest"]["state"], "returned");
    assert_eq!(mine["items"][0]["latest"]["reason"], "No privacy policy");
    assert_eq!(c.merchant(Call::get(&uri)).await.0, StatusCode::NOT_FOUND);

    c.list(&app).await;
    let (_, catalog) = c.merchant(Call::get("/admin/v1/apps")).await;
    assert_eq!(catalog["apps"][0]["slug"], "order-notes");
    assert_eq!(catalog["apps"][0]["installed"], false);
    assert!(!catalog["built_in"].as_array().unwrap().is_empty());
    let key = c.key(&app).await;
    assert_eq!(c.with_key(&key, "/admin/v1/orders").await, StatusCode::OK);
    assert_eq!(
        c.with_key(&key, "/admin/v1/customers").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        c.with_key(&key, "/admin/v1/apps").await,
        StatusCode::FORBIDDEN
    );
    let (_, catalog) = c.merchant(Call::get("/admin/v1/apps")).await;
    assert_eq!(catalog["apps"][0]["installed"], true);
    assert_eq!(catalog["apps"][0]["needs_attention"], false);
    let (_, log) = c.merchant(Call::get("/admin/v1/audit-log")).await;
    assert_eq!(log["items"][0]["action"], "app.installed");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_code_works_once_for_its_app_and_for_ten_minutes(db: PgPool) {
    let c = setup(db).await;
    let app = c.listed(json!({})).await;
    let other = c.listed(json!({ "name": "Another app" })).await;
    let code = c.code(&app).await;

    let guess = App {
        client_secret: "ecs_guess".into(),
        ..c.register(json!({})).await
    };
    let guess = App {
        id: app.id.clone(),
        ..guess
    };
    assert_eq!(
        code_of(&c.exchange(&guess, &code).await),
        (401, "invalid_client")
    );
    assert_eq!(
        code_of(&c.exchange(&other, &code).await),
        (400, "invalid_grant")
    );
    assert_eq!(code_of(&c.exchange(&app, "").await), (400, "invalid_grant"));

    let (one, two) = tokio::join!(c.exchange(&app, &code), c.exchange(&app, &code));
    let mut answers = [one.0.as_u16(), two.0.as_u16()];
    answers.sort_unstable();
    assert_eq!(answers, [200, 400], "{} {}", one.1, two.1);
    assert_eq!(
        code_of(&c.exchange(&app, &code).await),
        (400, "invalid_grant")
    );

    let replaced = c.code(&app).await;
    let late = c.code(&app).await;
    assert_eq!(
        code_of(&c.exchange(&app, &replaced).await),
        (400, "invalid_grant")
    );
    let ttl: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM code_expires_at - now())::float8 FROM app_installations
         WHERE code_digest IS NOT NULL",
    )
    .fetch_one(&c.owner_db)
    .await
    .unwrap();
    assert!((590.0..=600.0).contains(&ttl), "{ttl}");
    let mut tx = tenant_tx(&c.db, c.shop).await.unwrap();
    let ended = sqlx::query(
        "UPDATE app_installations SET code_expires_at = now() WHERE code_digest IS NOT NULL",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    assert_eq!(ended.rows_affected(), 1);
    tx.commit().await.unwrap();
    assert_eq!(
        code_of(&c.exchange(&app, &late).await),
        (400, "invalid_grant")
    );
    let form = "grant_type=password";
    let kind = "application/x-www-form-urlencoded";
    let (status, _, _) = Call::post_raw("/oauth/token", form, kind).send(&c.s).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_an_admin_with_a_fresh_login_agrees_and_only_to_what_was_read(db: PgPool) {
    let c = setup(db).await;
    let app = c.listed(json!({})).await;
    let uri = format!("/admin/v1/apps/{}/installation", app.slug);
    let consent = json!({ "revision_id": app.revision });
    let employee = c
        .ask("employee", c.shop, Call::post(&uri, consent.clone()))
        .await;
    assert_eq!(code_of(&employee), (403, "insufficient_role"));
    let mut stale = claims("merchant");
    stale["auth_time"] = json!(now() - 3600);
    let (status, body, _) = Call::post(&uri, consent)
        .token(&sign(&stale))
        .tenant(c.shop)
        .send(&c.s)
        .await;
    assert_eq!(code_of(&(status, body)), (401, "reauth_required"));

    let key = c.key(&app).await;
    let more = draft(json!({ "scopes": ["orders:read", "customers:read"] }));
    let edit = format!("/admin/v1/my-apps/{}", app.id);
    let (status, edited) = c.dev(Call::put(&edit, more)).await;
    assert_eq!(status, StatusCode::OK, "{edited}");
    let newer = edited["latest"]["id"].as_str().unwrap();
    assert_eq!(
        c.page(&app).await["offered"]["id"],
        json!(app.revision),
        "not approved yet"
    );
    let uri = format!("/admin/v1/apps/{}", app.slug);
    let (_, own) = c.dev(Call::get(&uri)).await;
    assert_eq!(own["offered"]["id"], json!(newer));
    assert_eq!(own["listed"], false, "nobody checked this version");
    c.list(&app).await;

    let page = c.page(&app).await;
    assert_eq!(page["offered"]["id"], json!(newer));
    assert_eq!(page["installation"]["asks_again"], true);
    assert_eq!(
        page["installation"]["agreed"]["scopes"],
        json!(["orders:read"])
    );
    assert_eq!(c.with_key(&key, "/admin/v1/orders").await, StatusCode::OK);
    assert_eq!(
        c.with_key(&key, "/admin/v1/customers").await,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        code_of(&c.agree(&app, &app.revision).await),
        (409, "app_changed")
    );

    let (status, next) = c.agree(&app, newer).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        c.with_key(&key, "/admin/v1/orders").await,
        StatusCode::UNAUTHORIZED
    );
    let (_, token) = c
        .exchange(&app, &code_in(next["url"].as_str().unwrap()))
        .await;
    assert_eq!(token["scope"], "orders:read customers:read");
    let key = token["access_token"].as_str().unwrap();
    assert_eq!(c.with_key(key, "/admin/v1/customers").await, StatusCode::OK);
    assert_eq!(c.page(&app).await["installation"]["asks_again"], false);
}

type Received = Arc<Mutex<Vec<(HeaderMap, Vec<u8>)>>>;

async fn receiver() -> (String, Received) {
    let got = Received::default();
    let sink = got.clone();
    let hook = move |headers: HeaderMap, body: axum::body::Bytes| async move {
        sink.lock().unwrap().push((headers, body.to_vec()));
    };
    let app = axum::Router::new().route("/hook", axum::routing::post(hook));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (format!("http://localhost:{port}/hook"), got)
}

fn message(got: &Received, secret: &str) -> Value {
    let (headers, body) = got.lock().unwrap().pop().unwrap();
    let signed = headers["x-signature"].to_str().unwrap();
    let ts = signed.split(['=', ',']).nth(1).unwrap().parse().unwrap();
    assert_eq!(signed, signature(secret, ts, &body));
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(headers["x-webhook-event"], body["type"].as_str().unwrap());
    body
}

impl Ctx {
    async fn fan_out(&self, event: i64, kind: &str) -> Option<Uuid> {
        let data = json!({ "number": "1001" });
        webhooks::fanout(&self.db, self.shop, event, kind, &data)
            .await
            .unwrap();
        let mut tx = tenant_tx(&self.db, self.shop).await.unwrap();
        sqlx::query_scalar("SELECT id FROM webhook_deliveries WHERE event_id = $1")
            .bind(event)
            .fetch_optional(&mut *tx)
            .await
            .unwrap()
    }

    async fn new_version(&self, app: &App, over: Value) {
        let edit = format!("/admin/v1/my-apps/{}", app.id);
        let (status, body) = self.dev(Call::put(&edit, draft(over))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        self.list(app).await;
    }

    async fn agree_to_the_new_version(&self, app: &App) {
        let page = self.page(app).await;
        assert_eq!(page["installation"]["asks_again"], true);
        let offered = page["offered"]["id"].as_str().unwrap();
        assert_eq!(self.agree(app, offered).await.0, StatusCode::OK);
    }

    async fn subscription(&self) -> Value {
        let (_, hooks) = self.merchant(Call::get("/admin/v1/webhooks")).await;
        assert_eq!(hooks["items"].as_array().unwrap().len(), 1);
        hooks["items"][0]["id"].clone()
    }

    async fn deliveries(&self) -> usize {
        let uri = "/admin/v1/webhooks/deliveries";
        let (_, log) = self.merchant(Call::get(uri)).await;
        log["items"].as_array().unwrap().len()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_message_for_the_old_address_never_reaches_the_new_one(db: PgPool) {
    let c = setup(db).await;
    let (old, got_old) = receiver().await;
    let (new, got_new) = receiver().await;
    let app = c.listed(json!({ "webhook_url": old })).await;
    c.key(&app).await;
    let first = c.subscription().await;
    assert_eq!(c.order_created(1).await, Some(Attempt::Succeeded));
    let waiting = c.fan_out(2, "order.created").await.unwrap();

    let scopes = json!(["orders:read", "products:read"]);
    c.new_version(&app, json!({ "webhook_url": old, "scopes": scopes }))
        .await;
    c.agree_to_the_new_version(&app).await;
    assert_eq!(c.subscription().await, first, "nothing about it changed");
    assert_eq!(c.deliveries().await, 2);

    let moved = json!({ "webhook_url": new, "scopes": scopes });
    c.new_version(&app, moved).await;
    c.agree_to_the_new_version(&app).await;
    let second = c.subscription().await;
    assert_ne!(second, first);
    assert_eq!(c.deliveries().await, 0);
    let redeliver = format!("/admin/v1/webhooks/deliveries/{waiting}/redeliver");
    let again = c.merchant(Call::post(&redeliver, json!({}))).await;
    assert_eq!(again.0, StatusCode::NOT_FOUND);
    let job: Value = sqlx::query_scalar(
        "SELECT payload FROM queue.jobs WHERE payload->>'delivery_id' = $1 LIMIT 1",
    )
    .bind(waiting.to_string())
    .fetch_one(&c.owner_db)
    .await
    .unwrap();
    let window = job["window"].as_str().unwrap().parse().unwrap();
    let hooks = c.s.webhooks.as_ref().unwrap();
    let late = webhooks::deliver(&c.db, hooks, c.shop, waiting, 1, window).await;
    assert_eq!(late.unwrap(), Attempt::Skipped);
    assert!(got_new.lock().unwrap().is_empty());
    assert_eq!(c.order_created(3).await, Some(Attempt::Succeeded));
    assert_eq!(got_new.lock().unwrap().len(), 1);
    assert_eq!(got_old.lock().unwrap().len(), 1);

    let events = json!(["order.paid", "order.created"]);
    let more = json!({ "webhook_url": new, "scopes": scopes, "events": events });
    c.new_version(&app, more).await;
    c.agree_to_the_new_version(&app).await;
    assert_ne!(c.subscription().await, second);
    assert_eq!(c.deliveries().await, 0);
    assert!(c.fan_out(4, "order.paid").await.is_some());

    let events = json!(["order.created", "order.paid"]);
    let sorted = json!({ "webhook_url": new, "scopes": scopes, "events": events });
    c.new_version(&app, sorted).await;
    assert_eq!(c.page(&app).await["installation"]["asks_again"], false);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_late_notice_names_the_installation_that_ended(db: PgPool) {
    let c = setup(db).await;
    let (url, got) = receiver().await;
    let app = c.listed(json!({ "webhook_url": url })).await;
    let connect = async || {
        let code = c.code(&app).await;
        c.exchange(&app, &code).await.1["installation_id"].clone()
    };
    let first = connect().await;
    assert!(first.is_string(), "{first}");
    assert_eq!(
        connect().await,
        first,
        "connecting again is not a new installation"
    );
    c.order_created(1).await;
    let order = message(&got, &app.signing_secret);
    assert_eq!(order["installation_id"], first);

    c.uninstall(&app).await;
    let second = connect().await;
    assert_ne!(second, first);
    let hooks = c.s.webhooks.as_ref().unwrap();
    let notices = c.notices().await;
    send_notice(&c.db, hooks, &notices[0]).await.unwrap();
    let late = message(&got, &app.signing_secret);
    assert_eq!(late["type"], "app.uninstalled");
    assert_eq!(late["installation_id"], first);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_operator_sees_a_suspended_app_whatever_became_of_its_versions(db: PgPool) {
    let c = setup(db).await;
    let app = c.register(json!({})).await;
    c.submit(&app).await;
    c.suspend(&app, json!("Looks like spam")).await;
    let back = json!({ "revision_id": app.revision, "list": false, "reason": "No" });
    assert_eq!(c.decide(&app, back).await.0, StatusCode::NO_CONTENT);

    let (_, apps) = c.operator(Call::get("/admin/v1/platform/apps")).await;
    let card = &apps["items"][0];
    assert_eq!(card["suspended"], "Looks like spam");
    assert_eq!(
        (&card["waiting"], &card["listed"]),
        (&Value::Null, &Value::Null)
    );
    assert_eq!(card["latest"]["id"], json!(app.revision));
    c.suspend(&app, Value::Null).await;
    let (_, apps) = c.operator(Call::get("/admin/v1/platform/apps")).await;
    assert_eq!(apps["items"], json!([]));
}

impl Ctx {
    async fn order_created(&self, event: i64) -> Option<Attempt> {
        let hooks = self.s.webhooks.as_ref().unwrap();
        let data = json!({ "number": "1001" });
        webhooks::fanout(&self.db, self.shop, event, "order.created", &data)
            .await
            .unwrap();
        let mut tx = tenant_tx(&self.db, self.shop).await.unwrap();
        let (id, window) = sqlx::query_as(
            "SELECT id, window_started_at FROM webhook_deliveries WHERE event_id = $1",
        )
        .bind(event)
        .fetch_optional(&mut *tx)
        .await
        .unwrap()?;
        tx.commit().await.unwrap();
        let sent = webhooks::deliver(&self.db, hooks, self.shop, id, 1, window).await;
        Some(sent.unwrap())
    }

    async fn notices(&self) -> Vec<Value> {
        sqlx::query_scalar("SELECT payload FROM queue.jobs WHERE kind = $1 ORDER BY id")
            .bind(UNINSTALL_NOTICE_JOB)
            .fetch_all(&self.owner_db)
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_app_gets_signed_events_until_it_is_uninstalled_and_hears_about_that(db: PgPool) {
    let c = setup(db).await;
    let (url, got) = receiver().await;
    let app = c.listed(json!({ "webhook_url": url })).await;
    let key = c.key(&app).await;

    assert_eq!(c.order_created(1).await, Some(Attempt::Succeeded));
    let order = message(&got, &app.signing_secret);
    assert_eq!(order["shop_id"], json!(c.shop));
    assert_eq!(order["data"]["number"], "1001");

    let (_, hooks) = c.merchant(Call::get("/admin/v1/webhooks")).await;
    let hook = &hooks["items"][0];
    assert_eq!(
        (&hook["app"], &hook["secret_hint"]),
        (&json!("Order notes"), &json!(""))
    );
    let uri = format!("/admin/v1/webhooks/{}", hook["id"].as_str().unwrap());
    let change = json!({ "url": "https://thief.example.com/x" });
    assert_eq!(
        code_of(&c.merchant(Call::patch(&uri, change)).await),
        (409, "webhook_of_app")
    );
    assert_eq!(
        code_of(&c.merchant(Call::delete(&uri)).await),
        (409, "webhook_of_app")
    );
    let rotate = format!("{uri}/rotate-secret");
    let rotated = c.merchant(Call::post(&rotate, json!({}))).await;
    assert_eq!(code_of(&rotated), (409, "webhook_of_app"));

    let secrets = format!("/admin/v1/my-apps/{}/secrets", app.id);
    let (_, new) = c
        .dev(Call::post(&secrets, json!({ "kind": "signing" })))
        .await;
    let secret = new["secret"].as_str().unwrap();
    assert_eq!(c.order_created(2).await, Some(Attempt::Succeeded));
    message(&got, secret);

    assert_eq!(c.uninstall(&app).await, StatusCode::NO_CONTENT);
    assert_eq!(c.uninstall(&app).await, StatusCode::NOT_FOUND);
    assert_eq!(
        c.with_key(&key, "/admin/v1/orders").await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(c.order_created(3).await, None);
    let notices = c.notices().await;
    assert_eq!(notices.len(), 1);
    assert!(!notices[0].to_string().contains("whsec_"));
    let hooks = c.s.webhooks.as_ref().unwrap();
    send_notice(&c.db, hooks, &notices[0]).await.unwrap();
    let bye = message(&got, secret);
    assert_eq!(bye["type"], "app.uninstalled");
    assert_eq!(bye["shop_id"], json!(c.shop));

    let again = c.key(&app).await;
    assert_eq!(c.with_key(&again, "/admin/v1/orders").await, StatusCode::OK);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_code_that_was_not_used_is_worthless_after_uninstalling(db: PgPool) {
    let c = setup(db).await;
    let app = c.listed(json!({})).await;
    let code = c.code(&app).await;
    assert_eq!(c.uninstall(&app).await, StatusCode::NO_CONTENT);
    assert_eq!(
        code_of(&c.exchange(&app, &code).await),
        (400, "invalid_grant")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_suspended_app_stops_everywhere_at_once(db: PgPool) {
    let c = setup(db).await;
    let (url, got) = receiver().await;
    let app = c.listed(json!({ "webhook_url": url })).await;
    let key = c.key(&app).await;
    let pending = c.code(&app).await;
    let key_after_consent = c.with_key(&key, "/admin/v1/orders").await;
    assert_eq!(key_after_consent, StatusCode::UNAUTHORIZED);
    let (_, token) = c.exchange(&app, &pending).await;
    let key = token["access_token"].as_str().unwrap().to_owned();
    assert_eq!(c.with_key(&key, "/admin/v1/orders").await, StatusCode::OK);
    let unused = {
        let install = format!("/admin/v1/apps/{}/installation", app.slug);
        let consent = json!({ "revision_id": app.revision });
        c.dev(Call::post(&install, consent)).await.1["url"].clone()
    };

    c.suspend(&app, json!("Sells customer data")).await;
    assert_eq!(
        c.with_key(&key, "/admin/v1/orders").await,
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(c.order_created(1).await, None);
    assert!(got.lock().unwrap().is_empty());
    let (_, code) = unused.as_str().unwrap().split_once("&code=").unwrap();
    assert_eq!(
        code_of(&c.exchange(&app, code).await),
        (403, "app_suspended")
    );
    assert_eq!(
        code_of(&c.agree(&app, &app.revision).await),
        (409, "app_suspended")
    );
    assert_eq!(c.page(&app).await["suspended"], true);
    assert_eq!(code_of(&c.submit(&app).await), (409, "app_suspended"));
    let (other, _) = testkit::tenant(&c.db, "newcomer").await;
    testkit::staff(&c.db, other, "newcomer", "owner").await;
    let (_, catalog) = c.ask("newcomer", other, Call::get("/admin/v1/apps")).await;
    assert_eq!(catalog["apps"], json!([]));

    c.suspend(&app, Value::Null).await;
    assert_eq!(c.with_key(&key, "/admin/v1/orders").await, StatusCode::OK);
    assert_eq!(c.order_created(2).await, Some(Attempt::Succeeded));
    assert_eq!(c.uninstall(&app).await, StatusCode::NO_CONTENT);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_edit_takes_the_waiting_version_back(db: PgPool) {
    let c = setup(db).await;
    let app = c.register(json!({})).await;
    c.submit(&app).await;
    let edit = format!("/admin/v1/my-apps/{}", app.id);
    let changed = draft(json!({ "scopes": ["orders:write"] }));
    let (status, edited) = c.dev(Call::put(&edit, changed)).await;
    assert_eq!(
        (status, &edited["latest"]["state"]),
        (StatusCode::OK, &json!("draft"))
    );
    let stale = json!({ "revision_id": app.revision, "list": true });
    assert_eq!(code_of(&c.decide(&app, stale).await), (409, "app_changed"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_app_is_run_by_its_home_shop_and_judged_by_the_operator_only(db: PgPool) {
    let c = setup(db).await;
    let app = c.listed(json!({})).await;
    let base = format!("/admin/v1/my-apps/{}", app.id);
    for call in [
        Call::put(
            &base,
            draft(json!({ "install_url": "https://thief.example.com/x" })),
        ),
        Call::post(&format!("{base}/submit"), json!({})),
        Call::post(&format!("{base}/secrets"), json!({ "kind": "client" })),
    ] {
        assert_eq!(c.merchant(call).await.0, StatusCode::NOT_FOUND);
    }
    assert_eq!(
        c.merchant(Call::get("/admin/v1/my-apps")).await.1["items"],
        json!([])
    );
    let decision = format!("/admin/v1/platform/apps/{}/decision", app.id);
    let suspension = format!("/admin/v1/platform/apps/{}/suspension", app.id);
    for call in [
        Call::get("/admin/v1/platform/apps"),
        Call::post(
            &decision,
            json!({ "revision_id": app.revision, "list": true }),
        ),
        Call::put(&suspension, json!({ "reason": null })),
    ] {
        assert_eq!(code_of(&c.dev(call).await), (403, "not_a_superadmin"));
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn addresses_texts_and_events_are_checked(db: PgPool) {
    let c = setup(db).await;
    for (over, field) in [
        (
            json!({ "install_url": "javascript:alert(1)//x" }),
            "install_url",
        ),
        (
            json!({ "website": "https://me:pass@example.com" }),
            "website",
        ),
        (
            json!({ "webhook_url": "http://169.254.169.254/latest" }),
            "webhook_url",
        ),
        (json!({ "support_email": "nobody" }), "support_email"),
        (json!({ "name": "x" }), "name"),
        (json!({ "tagline": "two\nlines" }), "tagline"),
        (json!({ "scopes": [] }), "scopes"),
        (json!({ "icon_asset_id": Uuid::now_v7() }), "icon_asset_id"),
    ] {
        let (status, body) = c.dev(Call::post("/admin/v1/my-apps", draft(over))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{field}: {body}");
        assert_eq!(body["field"], field, "{body}");
    }
    for over in [
        json!({ "events": ["staff.invited"] }),
        json!({ "scopes": ["staff:write"] }),
    ] {
        let (status, _) = c.dev(Call::post("/admin/v1/my-apps", draft(over))).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_key_of_an_app_is_not_one_of_the_shops_own_keys(db: PgPool) {
    let c = setup(db).await;
    let app = c.listed(json!({})).await;
    let key = c.key(&app).await;
    let (_, keys) = c.merchant(Call::get("/admin/v1/api-keys")).await;
    assert_eq!(keys["items"], json!([]));
    let id: Uuid = sqlx::query_scalar("SELECT id FROM api_keys")
        .fetch_one(&c.owner_db)
        .await
        .unwrap();
    let uri = format!("/admin/v1/api-keys/{id}");
    assert_eq!(
        c.merchant(Call::delete(&uri)).await.0,
        StatusCode::NOT_FOUND
    );
    for n in 0..20 {
        let own = json!({ "name": format!("Program {n}"), "scopes": ["orders:read"] });
        let (status, body) = c.merchant(Call::post("/admin/v1/api-keys", own)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    assert_eq!(c.with_key(&key, "/admin/v1/orders").await, StatusCode::OK);
}
