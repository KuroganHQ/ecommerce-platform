use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use commerce::themes::archive::{self, Source, TOKENS_FILE};
use commerce::themes::github::{self as theme_github, Github};
use commerce::themes::{self, StatusUpdate};
use hmac::{Hmac, KeyInit, Mac};
use platform::config::{AppEnv, GithubConfig};
use platform::db::tenant_tx;
use platform::http::SafeClient;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;
use crate::themes::default_theme;

const PATH: &str = "/admin/v1/themes/github";
const KEY: &str = include_str!("../../../../fixtures/github/test-key.pem");
const HOOK_SECRET: &str = "hook-secret";
const INSTALLATION: i64 = 71;
const REPOSITORY: i64 = 9001;
const NAME: &str = "acme/shop-theme";
const PROTECTED: &str =
    "Repository rule violations found\n\nChanges must be made through a pull request.";

type Files = BTreeMap<String, Vec<u8>>;

#[derive(Clone, Default)]
struct Commit {
    files: Files,
    parents: Vec<String>,
    message: String,
}

#[derive(Default)]
struct Hub {
    name: String,
    installed: bool,
    refuse: Option<(u16, &'static str)>,
    protected: bool,
    no_pulls: bool,
    another_worker: bool,
    meanwhile: Option<Uuid>,
    branches: BTreeMap<String, String>,
    commits: BTreeMap<String, Commit>,
    trees: BTreeMap<String, Files>,
    blobs: BTreeMap<String, Vec<u8>>,
    statuses: Vec<(String, String, String)>,
    pulls: Vec<Value>,
    made: usize,
}

fn tree_of(files: &Files) -> String {
    hex::encode(Sha256::digest(json!(files).to_string()))[..40].to_owned()
}

impl Hub {
    fn id(&mut self) -> String {
        self.made += 1;
        format!("{:040x}", 0xabc_0000 + self.made)
    }

    fn commit(&mut self, commit: Commit) -> String {
        let id = self.id();
        self.tree(commit.files.clone());
        self.commits.insert(id.clone(), commit);
        id
    }

    fn tree(&mut self, files: Files) -> String {
        let id = tree_of(&files);
        self.trees.insert(id.clone(), files);
        id
    }

    fn descends(&self, from: &str, to: &str) -> bool {
        from == to
            || self.commits[from]
                .parents
                .iter()
                .any(|p| self.descends(p, to))
    }
}

#[derive(Clone)]
struct StandIn {
    base: String,
    platform: Arc<OnceLock<(api::AppState, Uuid)>>,
    hub: Arc<Mutex<Hub>>,
}

fn no(status: u16, message: &str) -> Response {
    let status = StatusCode::from_u16(status).unwrap();
    (status, axum::Json(json!({ "message": message }))).into_response()
}

fn yes(status: u16, body: Value) -> Response {
    (StatusCode::from_u16(status).unwrap(), axum::Json(body)).into_response()
}

fn tarball(files: &Files) -> Vec<u8> {
    let around = |(p, b): (&String, &Vec<u8>)| (format!("acme-shop-theme-1a2b3c/{p}"), b.clone());
    archive::write(&Source {
        files: files.iter().map(around).collect(),
    })
}

fn signed(secret: &str, body: &str) -> String {
    let mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    let tag = mac.chain_update(body).finalize().into_bytes();
    format!("sha256={}", hex::encode(tag))
}

fn push_event(installation: i64, repository: i64, name: &str) -> String {
    json!({ "ref": name, "repository": { "id": repository },
            "installation": { "id": installation } })
    .to_string()
}

async fn webhook(s: &api::AppState, event: &str, body: String, signature: String) -> StatusCode {
    let call = Call::post_raw("/webhooks/github", body, "application/json")
        .header("x-github-event", event)
        .header("x-hub-signature-256", signature);
    call.send_text(s).await.0
}

async fn repos(
    State(s): State<StandIn>,
    Path(path): Path<String>,
    request: axum::extract::Request,
) -> Response {
    let main = |s: &StandIn| s.hub.lock().unwrap().branches.get("main").cloned();
    let (platform, tenant) = s.platform.get().unwrap().clone();
    let moves = request.method() == "PATCH";
    if moves && std::mem::take(&mut s.hub.lock().unwrap().another_worker) {
        let github = platform.github.as_ref().unwrap();
        let _ = theme_github::sync(&platform.db, github, &platform.storage, tenant).await;
    }
    let meanwhile = s.hub.lock().unwrap().meanwhile.take_if(|_| moves);
    if let Some(version) = meanwhile {
        let path = format!("/admin/v1/themes/revisions/{version}/publish");
        let boss = sign(&claims("boss"));
        let call = Call::post(&path, json!({})).token(&boss).tenant(tenant);
        assert_eq!(call.send(&platform).await.0, StatusCode::OK);
    }
    let before = main(&s);
    let answer = answer(&s, path, request).await;
    if main(&s) != before {
        let push = push_event(INSTALLATION, REPOSITORY, "refs/heads/main");
        let signature = signed(HOOK_SECRET, &push);
        let status = webhook(&platform, "push", push, signature).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }
    answer
}

async fn answer(s: &StandIn, path: String, request: axum::extract::Request) -> Response {
    let method = request.method().to_string();
    let asked = request.uri().query().unwrap_or("").to_owned();
    assert_eq!(request.headers()["authorization"], "Bearer installation");
    let body = axum::body::to_bytes(request.into_body(), usize::MAX)
        .await
        .unwrap();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let mut hub = s.hub.lock().unwrap();
    if let Some((status, message)) = hub.refuse {
        return no(status, message);
    }
    let Some(path) = path.strip_prefix(&format!("{}/", hub.name)) else {
        return no(301, "Moved Permanently");
    };
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let empty = hub.branches.is_empty();
    if let Some(branch) = path.strip_prefix("commits/heads/") {
        if empty {
            return no(409, "Git Repository is empty.");
        }
        let Some(sha) = hub.branches.get(branch) else {
            return no(422, "No commit found for SHA");
        };
        let c = &hub.commits[sha];
        return yes(
            200,
            json!({ "sha": sha, "commit": { "message": c.message, "author": { "name": "Jana" },
                    "tree": { "sha": tree_of(&c.files) } } }),
        );
    }
    if let Some(sha) = path.strip_prefix("tarball/") {
        let to = format!("{}/codeload/{sha}", s.base);
        return (StatusCode::FOUND, [(header::LOCATION, to)]).into_response();
    }
    if let Some(sha) = path.strip_prefix("statuses/") {
        assert!(body["description"].as_str().unwrap().chars().count() <= 140);
        hub.statuses.push((
            sha.to_owned(),
            text(&body["state"]),
            text(&body["description"]),
        ));
        return yes(201, json!({}));
    }
    if let Some(sha) = path.strip_prefix("git/trees/") {
        assert_eq!(asked, "recursive=1");
        let blob = |path: &String| json!({ "path": path, "mode": "100644", "type": "blob" });
        let mut tree: Vec<Value> = hub.trees[sha].keys().map(blob).collect();
        tree.push(json!({ "path": "src", "mode": "040000", "type": "tree" }));
        return yes(200, json!({ "sha": sha, "truncated": false, "tree": tree }));
    }
    if let Some(sha) = path.strip_prefix("git/commits/") {
        let tree = tree_of(&hub.commits[sha].files);
        return yes(200, json!({ "sha": sha, "tree": { "sha": tree } }));
    }
    if let Some(branch) = path.strip_prefix("git/refs/heads/") {
        assert_eq!(body["force"], false);
        let Some(from) = hub.branches.get(branch).cloned() else {
            return no(422, "Reference does not exist");
        };
        let to = text(&body["sha"]);
        if !hub.descends(&to, &from) {
            return no(422, "Update is not a fast forward");
        }
        if hub.protected {
            return no(422, PROTECTED);
        }
        hub.branches.insert(branch.to_owned(), to);
        return yes(200, json!({}));
    }
    match (method.as_str(), path) {
        ("PUT", "contents/README.md") if hub.protected => no(409, PROTECTED),
        ("PUT", "contents/README.md") => {
            let readme = STANDARD.decode(text(&body["content"])).unwrap();
            let sha = hub.commit(Commit {
                files: BTreeMap::from([("README.md".to_owned(), readme)]),
                ..Commit::default()
            });
            hub.branches.insert("main".into(), sha.clone());
            yes(201, json!({ "commit": { "sha": sha } }))
        }
        ("POST", _) if empty => no(409, "Git Repository is empty."),
        ("POST", "git/blobs") => {
            let id = hub.id();
            let bytes = STANDARD.decode(text(&body["content"])).unwrap();
            hub.blobs.insert(id.clone(), bytes);
            yes(201, json!({ "sha": id }))
        }
        ("POST", "git/trees") => {
            let mut files = hub.trees[&text(&body["base_tree"])].clone();
            for entry in body["tree"].as_array().unwrap() {
                let path = text(&entry["path"]);
                match (entry.get("content"), entry.get("sha")) {
                    (Some(content), None) => files.insert(path, text(content).into_bytes()),
                    (None, Some(Value::Null)) => files.remove(&path),
                    (None, Some(sha)) => files.insert(path, hub.blobs[&text(sha)].clone()),
                    _ => return no(422, "Must supply either tree.sha or tree.content"),
                };
            }
            yes(201, json!({ "sha": hub.tree(files) }))
        }
        ("POST", "git/commits") => {
            let files = hub.trees[&text(&body["tree"])].clone();
            let parents = body["parents"].as_array().unwrap().iter().map(text);
            let commit = Commit {
                files,
                parents: parents.collect(),
                message: text(&body["message"]),
            };
            yes(201, json!({ "sha": hub.commit(commit) }))
        }
        ("POST", "git/refs") => {
            let name = text(&body["ref"]).replace("refs/heads/", "");
            if hub.branches.contains_key(&name) {
                return no(422, "Reference already exists");
            }
            hub.branches.insert(name, text(&body["sha"]));
            yes(201, json!({}))
        }
        ("POST", "pulls") if hub.no_pulls => no(403, "Resource not accessible by integration"),
        ("POST", "pulls") => {
            if !hub.branches.contains_key(&text(&body["base"])) {
                return no(422, "Validation Failed: base invalid");
            }
            if hub.pulls.iter().any(|p| p["head"] == body["head"]) {
                return no(422, "A pull request already exists");
            }
            let mut pull = body;
            pull["number"] = json!(hub.pulls.len() + 1);
            hub.pulls.push(pull.clone());
            yes(201, pull)
        }
        ("GET", "pulls") => {
            let found = hub.pulls.iter().find(|p| {
                let head = p["head"].as_str().unwrap();
                asked.contains(&format!("head=acme:{head}"))
            });
            yes(200, json!(found.into_iter().collect::<Vec<_>>()))
        }
        _ => no(404, "Not Found"),
    }
}

async fn stand_in() -> StandIn {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let s = StandIn {
        base: format!("http://{}", listener.local_addr().unwrap()),
        platform: Arc::default(),
        hub: Arc::new(Mutex::new(Hub {
            name: NAME.into(),
            installed: true,
            ..Hub::default()
        })),
    };
    let person = |h: &HeaderMap| h["authorization"] == "Bearer person";
    let app = Router::new()
        .route(
            "/token",
            post(|body: String| async move {
                if body.contains("client_secret=app-secret") && body.contains("code=good") {
                    yes(200, json!({ "access_token": "person" }))
                } else {
                    yes(200, json!({ "error": "bad_verification_code" }))
                }
            }),
        )
        .route(
            "/api/user/installations",
            get(move |State(s): State<StandIn>, h: HeaderMap| async move {
                assert!(person(&h));
                let list = if s.hub.lock().unwrap().installed {
                    json!([{ "id": INSTALLATION, "suspended_at": null }])
                } else {
                    json!([])
                };
                yes(200, json!({ "installations": list }))
            }),
        )
        .route(
            "/api/user/installations/{id}/repositories",
            get(move |h: HeaderMap| async move {
                assert!(person(&h));
                let one = |id: i64, name: &str, push: bool| {
                    json!({ "id": id, "full_name": name, "default_branch": "main",
                            "permissions": { "push": push } })
                };
                let list = json!([
                    one(REPOSITORY, NAME, true),
                    one(9002, "acme/only-reading", false)
                ]);
                yes(200, json!({ "repositories": list }))
            }),
        )
        .route(
            "/api/app/installations/{id}/access_tokens",
            post(
                |State(s): State<StandIn>, body: axum::Json<Value>| async move {
                    let hub = s.hub.lock().unwrap();
                    if !hub.installed {
                        return no(404, "Not Found");
                    }
                    assert_eq!(body["repository_ids"], json!([REPOSITORY]));
                    let token = json!({ "token": "installation",
                                        "repositories": [{ "full_name": hub.name }] });
                    yes(201, token)
                },
            ),
        )
        .route(
            "/codeload/{sha}",
            get(
                |State(s): State<StandIn>, Path(sha): Path<String>, h: HeaderMap| async move {
                    assert!(h.get("authorization").is_none(), "no token leaves for here");
                    tarball(&s.hub.lock().unwrap().commits[&sha].files)
                },
            ),
        )
        .route("/api/repos/{*path}", axum::routing::any(repos))
        .with_state(s.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    s
}

fn tokens(buy: &str) -> Vec<u8> {
    archive::tokens_file(&json!({
        "colors": { "buy": buy }, "fonts": { "sans": "system-ui" }, "radius": { "md": "0.5rem" }
    }))
}

fn files(list: &[(&str, &[u8])]) -> Files {
    let owned = list.iter().map(|(p, b)| ((*p).to_owned(), b.to_vec()));
    owned.collect()
}

struct Ctx {
    s: api::AppState,
    github: Github,
    hub: StandIn,
    shop: Shop,
    boss: String,
    owner: PgPool,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 6).await;
    let shop = testkit::storefront::shop(&runtime, "shop").await;
    for (who, role) in [("boss", "owner"), ("second", "admin"), ("clerk", "staff")] {
        testkit::staff(&runtime, shop.tenant, who, role).await;
    }
    let mut s = state(runtime.clone(), &jwks, Duration::from_secs(30));
    default_theme(&s, &runtime).await;
    let hub = stand_in().await;
    let base = hub.base.clone();
    let env = move |key: &str| {
        Some(match key {
            "GITHUB_APP_SLUG" => "shop-themes".to_owned(),
            "GITHUB_APP_CLIENT_ID" => "Iv1.test".to_owned(),
            "GITHUB_APP_CLIENT_SECRET" => "app-secret".to_owned(),
            "GITHUB_APP_PRIVATE_KEY" => KEY.to_owned(),
            "GITHUB_APP_WEBHOOK_SECRET" => HOOK_SECRET.to_owned(),
            "GITHUB_APP_API_URL" => format!("{base}/api"),
            "GITHUB_APP_WEB_URL" => "https://hub.example".to_owned(),
            "GITHUB_APP_TOKEN_URL" => format!("{base}/token"),
            _ => return None,
        })
    };
    let config = GithubConfig::from_lookup(&env, AppEnv::Dev).unwrap();
    let fetch = SafeClient::new(["127.0.0.1".to_owned()]).unwrap();
    let github = Github::new(&config.unwrap(), fetch, ADMIN_ORIGIN).unwrap();
    s.github = Some(github.clone());
    let _ = hub.platform.set((s.clone(), shop.tenant));
    Ctx {
        s,
        github,
        hub,
        shop,
        boss: sign(&claims("boss")),
        owner: db,
        _jwks: jwks,
    }
}

fn state_of(url: &Value) -> String {
    let url: reqwest::Url = url.as_str().unwrap().parse().unwrap();
    let state = url.query_pairs().find(|(k, _)| k == "state");
    state.unwrap().1.into_owned()
}

impl Ctx {
    async fn call(&self, call: Call<'_>) -> (StatusCode, Value) {
        let call = call.token(&self.boss).tenant(self.shop.tenant);
        let (status, body, _) = call.send(&self.s).await;
        (status, body)
    }

    async fn begin(&self) -> String {
        let path = format!("{PATH}/start");
        let (status, to) = self.call(Call::post(&path, json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{to}");
        state_of(&to["url"])
    }

    async fn back(&self, state: &str, code: &str) -> (StatusCode, Value) {
        let path = format!("{PATH}/return");
        self.call(Call::post(&path, json!({ "state": state, "code": code })))
            .await
    }

    async fn choose(&self, repository: i64, branch: &str) -> (StatusCode, Value) {
        let body = json!({ "repository_id": repository, "branch": branch });
        self.call(Call::put(PATH, body)).await
    }

    async fn connect(&self) {
        let state = self.begin().await;
        let (status, found) = self.back(&state, "good").await;
        assert_eq!(status, StatusCode::OK, "{found}");
        let (status, view) = self.choose(REPOSITORY, "main").await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["connection"]["syncing"], true);
    }

    async fn sync(&self) {
        let (db, tenant) = (&self.s.db, self.shop.tenant);
        theme_github::sync(db, &self.github, &self.s.storage, tenant)
            .await
            .unwrap();
    }

    async fn view(&self) -> Value {
        let (status, view) = self.call(Call::get(PATH)).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        view["connection"].clone()
    }

    async fn versions(&self) -> Vec<Value> {
        let (_, list) = self.call(Call::get("/admin/v1/themes/revisions")).await;
        list["items"].as_array().unwrap().clone()
    }

    fn push(&self, message: &str, files: Files) -> String {
        let mut hub = self.hub.hub.lock().unwrap();
        let parents = hub.branches.get("main").cloned().into_iter().collect();
        let sha = hub.commit(Commit {
            files,
            parents,
            message: message.into(),
        });
        hub.branches.insert("main".into(), sha.clone());
        sha
    }

    fn head(&self) -> (String, Commit) {
        let hub = self.hub.hub.lock().unwrap();
        let sha = &hub.branches["main"];
        (sha.clone(), hub.commits[sha].clone())
    }

    fn statuses(&self, sha: &str) -> Vec<(String, String)> {
        let hub = self.hub.hub.lock().unwrap();
        let own = hub.statuses.iter().filter(|(s, ..)| s == sha);
        own.map(|(_, state, text)| (state.clone(), text.clone()))
            .collect()
    }

    async fn take_jobs(&self, kind: &str) -> Vec<Option<Uuid>> {
        let rows: Vec<Option<String>> = sqlx::query_scalar(
            "DELETE FROM queue.jobs WHERE kind = $1 RETURNING payload ->> 'revision_id'",
        )
        .bind(kind)
        .fetch_all(&self.owner)
        .await
        .unwrap();
        let ids = rows.into_iter().map(|id| id.map(|id| id.parse().unwrap()));
        ids.collect()
    }

    async fn finish(&self, version: &Value, status: &str, failures: Value) -> Uuid {
        let id: Uuid = version["id"].as_str().unwrap().parse().unwrap();
        let mut tx = tenant_tx(&self.s.db, self.shop.tenant).await.unwrap();
        sqlx::query(
            "UPDATE theme_revisions SET status = 'checking',
                    artifact_id = (SELECT id FROM platform.theme_artifacts LIMIT 1) WHERE id = $1",
        )
        .bind(id)
        .execute(&mut *tx)
        .await
        .unwrap();
        let update = StatusUpdate {
            status: status.into(),
            checks: json!({ "failures": failures }),
        };
        themes::builder_status(&mut tx, id, &update).await.unwrap();
        tx.commit().await.unwrap();
        for about in self.take_jobs(theme_github::REPORT_JOB).await {
            let (db, tenant) = (&self.s.db, self.shop.tenant);
            theme_github::report(db, &self.github, tenant, about.unwrap())
                .await
                .unwrap();
        }
        id
    }

    async fn publish(&self, id: Uuid) {
        let path = format!("/admin/v1/themes/revisions/{id}/publish");
        let (status, body) = self.call(Call::post(&path, json!({}))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }

    async fn work(&self) {
        while !self.take_jobs(theme_github::SYNC_JOB).await.is_empty() {
            self.sync().await;
        }
    }

    async fn ready(&self, files: &Files) -> Uuid {
        let made = self.upload(files).await;
        self.finish(&made, "ready", json!([])).await
    }

    fn proposed(&self) -> Files {
        let hub = self.hub.hub.lock().unwrap();
        let own = hub.pulls.last().unwrap()["head"].as_str().unwrap();
        hub.commits[&hub.branches[own]].files.clone()
    }

    fn proposed_parents(&self) -> Vec<String> {
        let hub = self.hub.hub.lock().unwrap();
        let own = hub.pulls.last().unwrap()["head"].as_str().unwrap();
        hub.commits[&hub.branches[own]].parents.clone()
    }

    async fn upload(&self, files: &Files) -> Value {
        let gz = archive::write(&Source {
            files: files.clone(),
        });
        let path = "/admin/v1/themes/revisions/upload";
        let (status, made) = self
            .call(Call::post_raw(path, gz, "application/gzip"))
            .await;
        assert_eq!(status, StatusCode::CREATED, "{made}");
        made
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_the_person_who_started_comes_back_and_only_once(db: PgPool) {
    let mut c = setup(db).await;
    let state = c.begin().await;

    let path = format!("{PATH}/return");
    let body = json!({ "state": state, "code": "good" });
    let second = sign(&claims("second"));
    let stolen = Call::post(&path, body).token(&second).tenant(c.shop.tenant);
    let (status, refused, _) = stolen.send(&c.s).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "theme_github_start_again");

    let (status, found) = c.back(&state, "good").await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(
        found["repositories"],
        json!([{ "id": REPOSITORY, "name": NAME, "default_branch": "main" }]),
        "only what the person can push to"
    );
    let (status, _) = c.back(&state, "good").await;
    assert_eq!(status, StatusCode::CONFLICT, "a state is good once");

    c.push("First", files(&[("notes.txt", b"x")]));
    let (status, _) = c.choose(9002, "main").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "GitHub did not offer it");
    let (status, refused) = c.choose(REPOSITORY, "no-such").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    let body = json!({ "repository_id": REPOSITORY, "branch": "main" });
    let (status, ..) = Call::put(PATH, body)
        .token(&second)
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "the list belongs to one person"
    );

    let clerk = sign(&claims("clerk"));
    for (call, expected) in [
        (Call::get(PATH), StatusCode::OK),
        (Call::delete(PATH), StatusCode::FORBIDDEN),
        (
            Call::post("/admin/v1/themes/github/start", json!({})),
            StatusCode::FORBIDDEN,
        ),
        (
            Call::post("/admin/v1/themes/github/sync", json!({})),
            StatusCode::FORBIDDEN,
        ),
    ] {
        let (status, ..) = call.token(&clerk).tenant(c.shop.tenant).send(&c.s).await;
        assert_eq!(status, expected);
    }

    c.s.github = None;
    let (status, _) = c.call(Call::get(PATH)).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "no app, no feature");
    let (_, me) = c.call(Call::get("/admin/v1/me")).await;
    assert_eq!(me["theme_github"], false);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_smaller_plan_connects_nothing_new_and_keeps_what_is_connected(db: PgPool) {
    let c = setup(db).await;
    c.push("First", files(&[("notes.txt", b"x")]));
    let state = c.begin().await;
    c.back(&state, "good").await;
    testkit::subscribed(&c.s.db, c.shop.tenant, "launch").await;
    let start = format!("{PATH}/start");
    for (status, refused) in [
        c.choose(REPOSITORY, "main").await,
        c.call(Call::post(&start, json!({}))).await,
    ] {
        assert_eq!(status, StatusCode::PAYMENT_REQUIRED, "{refused}");
        assert_eq!(refused["code"], "plan_feature_missing");
    }

    testkit::subscribed(&c.s.db, c.shop.tenant, "grow").await;
    let (status, connected) = c.choose(REPOSITORY, "main").await;
    assert_eq!(status, StatusCode::OK, "{connected}");
    testkit::subscribed(&c.s.db, c.shop.tenant, "launch").await;
    let sync = Call::post("/admin/v1/themes/github/sync", json!({}));
    let (status, body) = c.call(sync).await;
    assert!(status.is_success(), "{body}");
    let (status, _) = c.call(Call::delete(PATH)).await;
    assert!(status.is_success());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_person_is_led_to_the_choice_of_repositories(db: PgPool) {
    let c = setup(db).await;
    c.hub.hub.lock().unwrap().installed = false;
    let state = c.begin().await;
    let (status, next) = c.back(&state, "good").await;
    assert_eq!(status, StatusCode::OK, "{next}");
    let url = next["url"].as_str().unwrap();
    assert!(
        url.starts_with("https://hub.example/apps/shop-themes/installations/new?state="),
        "{url}"
    );
    c.hub.hub.lock().unwrap().installed = true;
    let (status, found) = c.back(&state_of(&next["url"]), "good").await;
    assert_eq!(status, StatusCode::OK, "{found}");
    assert_eq!(found["repositories"][0]["name"], NAME);

    let state = c.begin().await;
    let (status, _) = c.back(&state, "made-up").await;
    assert_eq!(status, StatusCode::CONFLICT);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_empty_repository_gets_the_live_theme_and_no_version(db: PgPool) {
    let c = setup(db).await;
    let before = c.versions().await.len();
    c.connect().await;
    c.sync().await;
    let (sha, head) = c.head();
    assert_eq!(
        head.files.keys().collect::<Vec<_>>(),
        ["README.md", "src/pages/index.astro", TOKENS_FILE]
    );
    assert_eq!(c.versions().await.len(), before);
    c.sync().await;
    let view = c.view().await;
    assert_eq!(view["syncing"], false);
    assert_eq!(view["version"]["active"], true, "{view}");
    assert_eq!(view["commit"]["sha"], sha);
    assert_eq!(c.versions().await.len(), before, "our own commit came back");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_branch_with_other_files_keeps_them(db: PgPool) {
    let c = setup(db).await;
    c.push(
        "Start",
        files(&[("README.md", b"# Ours"), ("docs/a.md", b"a")]),
    );
    c.connect().await;
    c.sync().await;
    let (_, head) = c.head();
    assert_eq!(head.files["README.md"], b"# Ours");
    assert_eq!(head.files["docs/a.md"], b"a");
    assert!(head.files.contains_key(TOKENS_FILE));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_push_makes_one_checked_version_and_publishes_nothing(db: PgPool) {
    let c = setup(db).await;
    let theme = files(&[
        (TOKENS_FILE, &tokens("#112233")),
        ("src/pages/index.astro", b"<h1>one</h1>"),
        (".github/ci.yml", b"on: push"),
    ]);
    let sha = c.push("Bigger title\n\nDetails", theme.clone());
    c.connect().await;
    let (db, storage) = (&c.s.db, &c.s.storage);
    let read = || theme_github::sync(db, &c.github, storage, c.shop.tenant);
    let (one, other) = tokio::join!(read(), read());
    assert!(one.is_ok() || other.is_ok());
    c.sync().await;
    let versions = c.versions().await;
    let live = versions.iter().find(|v| v["active"] == true).unwrap();
    assert_eq!(live["change"], "default");
    let made: Vec<_> = versions
        .iter()
        .filter(|v| v["change"] == "github")
        .collect();
    assert_eq!(made.len(), 1, "read twice, made once");
    assert_eq!(made[0]["origin"], "custom");
    assert_eq!(
        made[0]["github"],
        json!({ "sha": sha, "url": format!("https://hub.example/{NAME}/commit/{sha}"),
                "author": "Jana", "message": "Bigger title" })
    );
    assert_eq!(c.view().await["left_out"], 1);

    c.finish(made[0], "failed", json!(["lint: src/x.ts\nmore"]))
        .await;
    let said = c.statuses(&sha);
    assert_eq!(said[0].0, "pending");
    assert_eq!(
        said[1],
        ("failure".into(), "Version 2: lint: src/x.ts".into())
    );

    let mut next = theme;
    next.insert("src/pages/index.astro".into(), b"<h1>two</h1>".to_vec());
    c.push("Second", next.clone());
    next.insert("src/pages/index.astro".into(), b"<h1>three</h1>".to_vec());
    let newest = c.push("Third", next);
    c.sync().await;
    let version = &c.versions().await[0];
    assert_eq!(version["github"]["sha"], newest, "the newest push wins");
    assert_eq!(version["number"], 3);
    c.finish(version, "ready", json!([])).await;
    assert_eq!(
        c.statuses(&newest).last().unwrap(),
        &(
            "success".to_owned(),
            "Version 3 is ready to be published".to_owned()
        )
    );
    assert_eq!(
        c.versions()
            .await
            .iter()
            .filter(|v| v["active"] == true)
            .count(),
        1
    );
    assert_ne!(c.versions().await[0]["active"], true);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_bad_file_is_said_on_the_commit_and_the_next_push_heals_it(db: PgPool) {
    let c = setup(db).await;
    let mut theme = files(&[
        (TOKENS_FILE, &tokens("#112233")),
        ("src/.hidden", b"x"),
        ("src/pages/index.astro", b"x"),
    ]);
    let sha = c.push("Broken", theme.clone());
    c.connect().await;
    c.sync().await;
    let view = c.view().await;
    assert_eq!(view["problem"], "bad_files");
    let why = view["problem_details"][0].as_str().unwrap();
    assert!(why.contains("src/.hidden"), "{why}");
    let said = c.statuses(&sha);
    assert!(said[0].0 == "failure" && said[0].1.contains("src/.hidden"));
    c.sync().await;
    assert_eq!(
        c.view().await["problem"],
        "bad_files",
        "still the same commit"
    );
    theme.remove("src/.hidden");
    c.push("Fixed", theme);
    c.sync().await;
    let view = c.view().await;
    assert_eq!(view["problem"], Value::Null);
    assert_eq!(view["version"]["change"], "github");

    let empty = files(&[("README.md", b"x")]);
    c.push("Threw it all away", empty);
    c.sync().await;
    let view = c.view().await;
    assert_eq!(
        view["problem_details"],
        json!(["theme.tokens.json is missing"])
    );
    assert_eq!(
        c.head().1.files.len(),
        1,
        "a used branch is not filled again"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_push_waits_while_three_versions_are_checked(db: PgPool) {
    let c = setup(db).await;
    let theme = files(&[
        (TOKENS_FILE, &tokens("#112233")),
        ("src/pages/index.astro", b"x"),
    ]);
    let mut uploads = vec![];
    for _ in 0..3 {
        uploads.push(c.upload(&theme).await);
    }
    c.push("While busy", theme);
    c.connect().await;
    c.take_jobs(theme_github::SYNC_JOB).await;
    c.sync().await;
    let view = c.view().await;
    assert_eq!(view["problem"], "waiting");
    assert_eq!(view["version"], Value::Null);
    let again = c.take_jobs(theme_github::SYNC_JOB).await;
    assert_eq!(again.len(), 1, "it is tried again");
    c.finish(&uploads[0], "failed", json!(["x"])).await;
    c.sync().await;
    let view = c.view().await;
    assert_eq!(view["problem"], Value::Null);
    assert_eq!(view["version"]["number"], 5);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_published_version_goes_to_the_branch_or_to_a_pull_request(db: PgPool) {
    let c = setup(db).await;
    let mut theme = files(&[
        (TOKENS_FILE, &tokens("#112233")),
        ("src/pages/index.astro", b"one"),
        ("src/old.ts", b"old"),
        ("docs/notes.md", b"ours"),
    ]);
    c.push("Start", theme.clone());
    c.connect().await;
    c.sync().await;
    let from_branch = c.versions().await[0].clone();
    let id = c.finish(&from_branch, "ready", json!([])).await;
    c.publish(id).await;
    let start = c.head().0;
    c.work().await;
    assert_eq!(c.head().0, start, "it is there already");

    let font = [0u8, 159, 146, 150];
    let admins = files(&[
        (TOKENS_FILE, &tokens("#445566")),
        ("src/pages/index.astro", b"two"),
        ("public/font.woff2", &font),
    ]);
    let made = c.upload(&admins).await;
    let id = c.finish(&made, "ready", json!([])).await;
    c.work().await;
    let before = c.head().0;
    assert_eq!(before, start, "only a published version goes there");
    c.publish(id).await;
    c.work().await;
    let (sha, head) = c.head();
    assert_eq!(head.parents, [before]);
    assert_eq!(
        head.files.keys().collect::<Vec<_>>(),
        [
            "docs/notes.md",
            "public/font.woff2",
            "src/pages/index.astro",
            TOKENS_FILE
        ]
    );
    assert_eq!(head.files["public/font.woff2"], font);
    let count = c.versions().await.len();
    c.hub
        .hub
        .lock()
        .unwrap()
        .branches
        .insert("main".into(), head.parents[0].clone());
    c.sync().await;
    assert_eq!(
        c.view().await["version"]["id"],
        from_branch["id"],
        "somebody took our commit off the branch"
    );
    c.hub
        .hub
        .lock()
        .unwrap()
        .branches
        .insert("main".into(), sha.clone());
    c.sync().await;
    assert_eq!(
        c.versions().await.len(),
        count,
        "a known commit makes no version"
    );
    let view = c.view().await;
    assert_eq!(view["commit"]["sha"], sha);
    assert_eq!(view["version"]["id"], id.to_string());

    theme.insert("src/pages/index.astro".into(), b"from a developer".to_vec());
    let theirs = c.push("Meanwhile", theme);
    let made = c.upload(&admins).await;
    let id = c.finish(&made, "ready", json!([])).await;
    c.publish(id).await;
    c.work().await;
    assert_eq!(c.head().0, theirs, "nothing was overwritten");
    let view = c.view().await;
    assert_eq!(
        view["proposed"]["pull_request"],
        format!("https://hub.example/{NAME}/pull/1")
    );
    {
        let hub = c.hub.hub.lock().unwrap();
        let own = hub.pulls[0]["head"].as_str().unwrap();
        assert_eq!(
            hub.commits[&hub.branches[own]].parents,
            std::slice::from_ref(&theirs)
        );
        assert_eq!(hub.pulls[0]["base"], "main");
    }
    c.sync().await;
    assert_eq!(c.hub.hub.lock().unwrap().pulls.len(), 1, "a second try");

    let merged = c.head().1.files;
    c.push("Merge pull request #1", merged);
    c.sync().await;
    let view = c.view().await;
    assert_eq!(view["version"]["change"], "github");
    assert_eq!(view["proposed"], Value::Null, "the branch has gone on");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_version_that_never_was_in_the_repository_is_only_proposed(db: PgPool) {
    let c = setup(db).await;
    let theirs = files(&[
        (TOKENS_FILE, &tokens("#112233")),
        ("src/a.ts", b"theirs"),
        ("docs/a.md", b"a"),
    ]);
    let head = c.push("Theirs", theirs);
    c.connect().await;
    c.sync().await;
    let own = files(&[(TOKENS_FILE, &tokens("#000000")), ("src/b.ts", b"own")]);
    c.publish(c.ready(&own).await).await;
    c.work().await;
    assert_eq!(c.head().0, head);
    assert_eq!(c.hub.hub.lock().unwrap().pulls.len(), 1);
    let mut whole = own.clone();
    whole.insert("docs/a.md".into(), b"a".to_vec());
    assert_eq!(c.proposed(), whole, "the version, and what is no theme");

    c.hub.hub.lock().unwrap().branches.remove("main");
    c.publish(c.ready(&own).await).await;
    c.work().await;
    assert_eq!(c.view().await["problem"], "no_branch", "staff are told");
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_githubs_own_push_to_the_connected_branch_asks_for_a_reading(db: PgPool) {
    let c = setup(db).await;
    c.push("Start", files(&[(TOKENS_FILE, &tokens("#112233"))]));
    c.connect().await;
    c.take_jobs(theme_github::SYNC_JOB).await;
    let push = push_event;
    let send = async |event: &str, body: String, signature: String| {
        let status = webhook(&c.s, event, body, signature).await;
        (status, c.take_jobs(theme_github::SYNC_JOB).await.len())
    };
    let good = push(INSTALLATION, REPOSITORY, "refs/heads/main");
    let forged = signed("another", &good);
    assert_eq!(
        send("push", good.clone(), forged).await,
        (StatusCode::UNAUTHORIZED, 0)
    );
    assert_eq!(
        send("push", good.clone(), String::new()).await,
        (StatusCode::UNAUTHORIZED, 0)
    );
    let own = signed(HOOK_SECRET, &good);
    let changed = push(INSTALLATION, REPOSITORY, "refs/heads/other");
    assert_eq!(
        send("push", changed, own.clone()).await,
        (StatusCode::UNAUTHORIZED, 0)
    );
    for (installation, repository, name) in [
        (INSTALLATION + 1, REPOSITORY, "refs/heads/main"),
        (INSTALLATION, REPOSITORY + 1, "refs/heads/main"),
        (INSTALLATION, REPOSITORY, "refs/heads/other"),
        (INSTALLATION, REPOSITORY, "refs/tags/main"),
    ] {
        let body = push(installation, repository, name);
        let signature = signed(HOOK_SECRET, &body);
        assert_eq!(
            send("push", body, signature).await,
            (StatusCode::NO_CONTENT, 0),
            "{installation} {repository} {name}"
        );
    }
    assert_eq!(
        send("ping", good.clone(), own.clone()).await,
        (StatusCode::NO_CONTENT, 0)
    );
    assert_eq!(send("push", good, own).await, (StatusCode::NO_CONTENT, 1));
    let long = json!({
        "ref": "refs/heads/main", "repository": { "id": REPOSITORY },
        "installation": { "id": INSTALLATION }, "commits": ["x".repeat(3 * 1024 * 1024)],
    })
    .to_string();
    let own = signed(HOOK_SECRET, &long);
    assert_eq!(
        send("push", long.clone(), signed("another", &long)).await,
        (StatusCode::UNAUTHORIZED, 0)
    );
    assert_eq!(
        send("push", long, own).await,
        (StatusCode::NO_CONTENT, 1),
        "a push of many commits is read too"
    );
    assert_eq!(c.view().await["syncing"], true);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_renamed_a_lost_and_a_busy_repository(db: PgPool) {
    let c = setup(db).await;
    c.push("Start", files(&[(TOKENS_FILE, &tokens("#112233"))]));
    c.connect().await;
    c.sync().await;
    c.hub.hub.lock().unwrap().name = "acme/new-name".into();
    c.sync().await;
    let view = c.view().await;
    assert_eq!(view["repository"], "acme/new-name");
    assert_eq!(view["problem"], Value::Null);

    c.take_jobs(theme_github::SYNC_JOB).await;
    c.hub.hub.lock().unwrap().refuse = Some((429, "slow down"));
    c.sync().await;
    assert_eq!(c.view().await["problem"], "busy");
    assert_eq!(c.take_jobs(theme_github::SYNC_JOB).await.len(), 1);

    c.hub.hub.lock().unwrap().refuse = Some((502, "down"));
    let (db, storage) = (&c.s.db, &c.s.storage);
    let tried = theme_github::sync(db, &c.github, storage, c.shop.tenant).await;
    assert!(tried.is_err(), "the job runs again");
    assert_eq!(c.view().await["problem"], "unreachable");

    c.hub.hub.lock().unwrap().refuse = None;
    c.hub.hub.lock().unwrap().branches.clear();
    c.hub.hub.lock().unwrap().installed = false;
    c.sync().await;
    assert_eq!(c.view().await["problem"], "no_access");

    let (status, _) = c.call(Call::delete(PATH)).await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    let (_, view) = c.call(Call::get(PATH)).await;
    assert_eq!(view["connection"], Value::Null);
    let count = c.versions().await.len();
    c.sync().await;
    assert_eq!(c.versions().await.len(), count, "the versions stay");
}

#[sqlx::test(migrations = "../../migrations")]
async fn going_back_to_an_earlier_version_reaches_the_repository_too(db: PgPool) {
    let c = setup(db).await;
    c.connect().await;
    c.sync().await;
    let theme = |buy: &str, page: &[u8]| {
        files(&[(TOKENS_FILE, &tokens(buy)), ("src/pages/index.astro", page)])
    };
    let of_theme = |c: &Ctx| {
        let mut all = c.head().1.files;
        all.remove("README.md");
        all
    };
    let (first, second) = (theme("#111111", b"A"), theme("#222222", b"B"));
    let (a, b) = (c.ready(&first).await, c.ready(&second).await);
    for (id, content) in [(a, &first), (b, &second), (a, &first), (b, &second)] {
        let before = c.head().0;
        c.publish(id).await;
        c.work().await;
        let (_, head) = c.head();
        assert_eq!(head.parents, [before], "on top of what was live");
        assert_eq!(&of_theme(&c), content);
        c.sync().await;
        let view = c.view().await;
        assert_eq!(view["version"]["id"], id.to_string(), "{view}");
        assert_eq!(view["proposed"], Value::Null);
    }
    assert_eq!(
        c.versions().await.len(),
        3,
        "our own commits make no version"
    );

    let mut pushed = theme("#333333", b"C");
    pushed.insert("docs/a.md".into(), b"a".to_vec());
    let theirs = c.push("From a developer", pushed);
    c.sync().await;
    let from_branch = c.versions().await[0].clone();
    let dev = c.finish(&from_branch, "ready", json!([])).await;
    c.publish(dev).await;
    c.work().await;
    assert_eq!(c.head().0, theirs, "the branch holds it already");
    c.publish(a).await;
    c.work().await;
    let mut whole = first.clone();
    whole.insert("docs/a.md".into(), b"a".to_vec());
    assert_eq!(c.head().1.files, whole);
    c.publish(dev).await;
    c.work().await;
    assert_eq!(c.head().1.files["src/pages/index.astro"], b"C");
    let dev_version = |list: Vec<Value>| list.into_iter().find(|v| v["id"] == dev.to_string());
    let kept = dev_version(c.versions().await).unwrap();
    assert_eq!(kept["github"]["author"], "Jana", "it stays their change");

    let mut more = c.head().1.files;
    more.insert("src/new.ts".into(), b"new".to_vec());
    let moved = c.push("Not published", more);
    c.sync().await;
    c.publish(b).await;
    c.work().await;
    assert_eq!(c.head().0, moved, "an unpublished push is never reverted");
    let view = c.view().await;
    assert_eq!(view["proposed"]["revision_id"], b.to_string());
    c.sync().await;
    assert_eq!(c.hub.hub.lock().unwrap().pulls.len(), 1, "a second try");
    assert_eq!(c.view().await["proposed"]["revision_id"], b.to_string());
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_readme_belongs_to_the_repository(db: PgPool) {
    let c = setup(db).await;
    let theirs = files(&[
        (TOKENS_FILE, &tokens("#112233")),
        ("src/a.ts", b"theirs"),
        ("README.md", b"# Ours"),
    ]);
    c.push("Start", theirs);
    c.connect().await;
    c.sync().await;
    assert_eq!(c.view().await["left_out"], 0, "nobody has to hear about it");
    let from_branch = c.versions().await[0].clone();
    let id = c.finish(&from_branch, "ready", json!([])).await;
    c.publish(id).await;
    let mut without = files(&[(TOKENS_FILE, &tokens("#445566")), ("src/a.ts", b"new")]);
    c.publish(c.ready(&without).await).await;
    c.work().await;
    assert_eq!(c.head().1.files["src/a.ts"], b"new");
    assert_eq!(c.head().1.files["README.md"], b"# Ours", "not deleted");
    without.insert("README.md".into(), b"# Of the shop".to_vec());
    without.insert("src/a.ts".into(), b"newer".to_vec());
    c.publish(c.ready(&without).await).await;
    c.work().await;
    assert_eq!(c.head().1.files["src/a.ts"], b"newer");
    assert_eq!(c.head().1.files["README.md"], b"# Ours", "not written");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refusal_of_github_is_explained(db: PgPool) {
    let c = setup(db).await;
    c.hub.hub.lock().unwrap().protected = true;
    c.connect().await;
    c.sync().await;
    let words = "Repository rule violations found Changes must be made through a pull request.";
    let view = c.view().await;
    assert_eq!(view["problem"], "protected_branch", "an empty repository");
    assert_eq!(view["problem_details"], json!([words]));

    c.push("Start", files(&[("docs/a.md", b"a")]));
    c.sync().await;
    let view = c.view().await;
    assert_eq!(view["problem"], "protected_branch");
    assert_eq!(view["problem_details"], json!([words]));
    assert_eq!(c.head().1.files.len(), 1);
    assert_eq!(
        c.versions().await[0]["github"],
        Value::Null,
        "a commit GitHub refused belongs to no version"
    );
    c.hub.hub.lock().unwrap().protected = false;
    c.sync().await;
    assert_eq!(c.view().await["problem"], Value::Null, "read now helps");
    assert!(c.head().1.files.contains_key(TOKENS_FILE));

    c.hub.hub.lock().unwrap().protected = true;
    c.hub.hub.lock().unwrap().no_pulls = true;
    let own = files(&[(TOKENS_FILE, &tokens("#445566")), ("src/a.ts", b"new")]);
    let id = c.ready(&own).await;
    c.publish(id).await;
    c.work().await;
    let view = c.view().await;
    assert_eq!(view["problem"], "refused");
    assert_eq!(
        view["problem_details"],
        json!(["Resource not accessible by integration"])
    );
    c.hub.hub.lock().unwrap().no_pulls = false;
    c.sync().await;
    let view = c.view().await;
    assert_eq!(view["problem"], Value::Null);
    assert_eq!(view["proposed"]["revision_id"], id.to_string());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_proposal_on_top_of_a_broken_push_leaves_none_of_it(db: PgPool) {
    let c = setup(db).await;
    let theirs = files(&[
        (TOKENS_FILE, &tokens("#112233")),
        ("src/.hidden", b"x"),
        ("src/a.ts", b"theirs"),
        ("LICENSE", b"MIT"),
    ]);
    let head = c.push("Broken", theirs);
    c.connect().await;
    c.sync().await;
    assert_eq!(c.view().await["problem"], "bad_files");
    let mut own = files(&[(TOKENS_FILE, &tokens("#000000")), ("src/b.ts", b"own")]);
    c.publish(c.ready(&own).await).await;
    c.work().await;
    assert_eq!(c.head().0, head);
    own.insert("LICENSE".into(), b"MIT".to_vec());
    assert_eq!(c.proposed(), own);
}

#[sqlx::test(migrations = "../../migrations")]
async fn our_first_push_comes_back_while_the_first_reading_goes_on(db: PgPool) {
    let c = setup(db).await;
    c.connect().await;
    c.take_jobs(theme_github::SYNC_JOB).await;
    c.hub.hub.lock().unwrap().another_worker = true;
    c.sync().await;
    let first = |c: &Ctx| {
        let hub = c.hub.hub.lock().unwrap();
        let ours = hub.commits.values();
        ours.filter(|commit| commit.message == "Add the shop's theme")
            .count()
    };
    assert_eq!(first(&c), 1, "one reading at a time");
    let asked = c.take_jobs(theme_github::SYNC_JOB).await;
    assert!(!asked.is_empty(), "GitHub told us of our own pushes");
    c.sync().await;
    assert_eq!(first(&c), 1);
    let view = c.view().await;
    assert_eq!(view["commit"]["sha"], c.head().0);
    assert_eq!(
        (&view["syncing"], &view["problem"]),
        (&json!(false), &Value::Null)
    );
    assert_eq!(c.versions().await.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_proposals_leave_the_branch_where_it_is(db: PgPool) {
    let c = setup(db).await;
    let theirs = files(&[
        (TOKENS_FILE, &tokens("#112233")),
        ("src/a.ts", b"theirs"),
        ("docs/a.md", b"a"),
    ]);
    let head = c.push("Not published", theirs);
    c.connect().await;
    c.sync().await;
    for (n, page) in [b"one", b"two"].into_iter().enumerate() {
        let mut own = files(&[(TOKENS_FILE, &tokens("#000000")), ("src/b.ts", page)]);
        let version = c.ready(&own).await;
        c.publish(version).await;
        c.work().await;
        c.sync().await;
        assert_eq!(c.head().0, head, "the branch waits for its owner");
        assert_eq!(c.hub.hub.lock().unwrap().pulls.len(), n + 1);
        own.insert("docs/a.md".into(), b"a".to_vec());
        assert_eq!(c.proposed(), own);
        assert_eq!(
            c.proposed_parents(),
            std::slice::from_ref(&head),
            "on the real head"
        );
        let view = c.view().await;
        assert_eq!(view["proposed"]["revision_id"], version.to_string());
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn going_back_while_a_version_is_sent(db: PgPool) {
    let c = setup(db).await;
    c.connect().await;
    c.sync().await;
    let theme = |page: &[u8]| files(&[(TOKENS_FILE, &tokens("#111111")), ("src/a.ts", page)]);
    let (a, b) = (c.ready(&theme(b"A")).await, c.ready(&theme(b"B")).await);
    c.publish(a).await;
    c.work().await;
    c.publish(b).await;
    c.hub.hub.lock().unwrap().meanwhile = Some(a);
    c.work().await;
    c.work().await;
    c.sync().await;
    assert_eq!(c.head().1.files["src/a.ts"], b"A", "what customers see");
    let view = c.view().await;
    assert_eq!(view["version"]["id"], a.to_string());
    assert_eq!(view["version"]["active"], true);
    assert_eq!(c.hub.hub.lock().unwrap().pulls.len(), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_push_does_not_forget_a_refused_version(db: PgPool) {
    let c = setup(db).await;
    c.push("Theirs", files(&[(TOKENS_FILE, &tokens("#112233"))]));
    c.connect().await;
    c.sync().await;
    c.hub.hub.lock().unwrap().no_pulls = true;
    let own = files(&[(TOKENS_FILE, &tokens("#445566")), ("src/a.ts", b"new")]);
    let version = c.ready(&own).await;
    c.publish(version).await;
    c.work().await;
    assert_eq!(c.view().await["problem"], "refused");
    let mut pushed = c.head().1.files;
    pushed.insert("src/b.ts".into(), b"theirs".to_vec());
    let head = c.push("One more", pushed);
    c.sync().await;
    c.work().await;
    let view = c.view().await;
    assert_eq!(view["problem"], "refused", "it still has to get there");
    assert_eq!(view["commit"]["sha"], head, "and the push was read");
    c.hub.hub.lock().unwrap().no_pulls = false;
    let (status, _) = c
        .call(Call::post("/admin/v1/themes/github/sync", json!({})))
        .await;
    assert_eq!(status, StatusCode::ACCEPTED);
    c.sync().await;
    c.work().await;
    let view = c.view().await;
    assert_eq!(view["problem"], Value::Null);
    assert_eq!(view["proposed"]["revision_id"], version.to_string());
    assert_eq!(c.proposed(), own);
    assert_eq!(c.proposed_parents(), [head]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_edit_of_a_pushed_version_follows_it_on_the_branch(db: PgPool) {
    let c = setup(db).await;
    let theirs = files(&[(TOKENS_FILE, &tokens("#112233")), ("src/a.ts", b"theirs")]);
    let pushed = c.push("Not published", theirs.clone());
    c.connect().await;
    c.sync().await;
    let from_branch = c.view().await["version"].clone();
    let base = c.finish(&from_branch, "ready", json!([])).await;
    let path = format!("/admin/v1/themes/revisions/{base}/code");
    let (status, code) = c.call(Call::get(&path)).await;
    assert_eq!(status, StatusCode::OK, "{code}");
    let change = json!({ "state": code["state"],
                         "files": [{ "path": "src/b.ts", "text": "edit" }] });
    let (status, saved) = c.call(Call::post(&path, change)).await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(saved["parent_id"], base.to_string());
    let edit = c.finish(&saved, "ready", json!([])).await;
    let mut edited = theirs;
    edited.insert("src/b.ts".into(), b"edit".to_vec());
    c.publish(edit).await;
    c.work().await;
    let (_, head) = c.head();
    assert_eq!((head.parents, head.files), (vec![pushed], edited));
    assert_eq!(c.hub.hub.lock().unwrap().pulls.len(), 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_proposal_somebody_worked_on_is_theirs(db: PgPool) {
    let c = setup(db).await;
    c.push("Theirs", files(&[(TOKENS_FILE, &tokens("#112233"))]));
    c.connect().await;
    c.sync().await;
    let theme = |page: &[u8]| files(&[(TOKENS_FILE, &tokens("#111111")), ("src/a.ts", page)]);
    let (first, second) = (theme(b"A"), theme(b"B"));
    let (a, b) = (c.ready(&first).await, c.ready(&second).await);
    c.publish(a).await;
    c.work().await;
    assert_eq!(c.proposed(), first);
    let (branch, fixed) = {
        let mut hub = c.hub.hub.lock().unwrap();
        let branch = hub.pulls[0]["head"].as_str().unwrap().to_owned();
        let mut files = first.clone();
        files.insert("src/fix.ts".into(), b"a fix".to_vec());
        let parents = vec![hub.branches[&branch].clone()];
        let sha = hub.commit(Commit {
            files,
            parents,
            message: "Fix".into(),
        });
        hub.branches.insert(branch.clone(), sha.clone());
        (branch, sha)
    };
    c.publish(b).await;
    c.work().await;
    c.publish(a).await;
    c.work().await;
    assert_eq!(c.proposed(), first, "what customers see, without the fix");
    {
        let hub = c.hub.hub.lock().unwrap();
        assert_eq!(hub.branches[&branch], fixed, "their work stays");
        assert_ne!(hub.pulls.last().unwrap()["head"], json!(branch));
        assert_eq!(hub.pulls.len(), 3);
    }
    let view = c.view().await;
    assert_eq!(view["proposed"]["revision_id"], a.to_string());

    c.publish(b).await;
    c.work().await;
    assert_eq!(
        c.hub.hub.lock().unwrap().pulls.len(),
        3,
        "an untouched proposal is found again"
    );
    let view = c.view().await;
    assert_eq!(view["proposed"]["revision_id"], b.to_string());
}
