use std::sync::Arc;
use std::time::Duration;

use axum::http::StatusCode;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use commerce::themes::archive;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::common::*;
use crate::themes::{Ctx, setup};

const PAGE: &str = "src/pages/index.astro";

impl Ctx {
    async fn live(&self) -> String {
        self.version("ORDER BY number LIMIT 1").await
    }

    async fn version(&self, which: &str) -> String {
        let mut tx = platform::db::tenant_tx(&self.s.db, self.shop.tenant)
            .await
            .unwrap();
        let id: Uuid = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT id FROM theme_revisions {which}"
        )))
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        id.to_string()
    }

    async fn sql(&self, query: &'static str) {
        let mut tx = platform::db::tenant_tx(&self.s.db, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query(query).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn call(&self, call: Call<'_>) -> (StatusCode, Value) {
        let call = call.token(&self.owner).tenant(self.shop.tenant);
        let (status, body, _) = call.send(&self.s).await;
        (status, body)
    }

    async fn read(&self, id: &str) -> Value {
        let (status, body) = self.call(Call::get(&at(id, "code"))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn save(&self, id: &str, body: Value) -> (StatusCode, Value) {
        self.call(Call::post(&at(id, "code"), body)).await
    }
}

fn at(id: &str, tail: &str) -> String {
    format!("/admin/v1/themes/revisions/{id}/{tail}")
}

fn file<'a>(code: &'a Value, path: &str) -> &'a Value {
    code["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["path"] == path)
        .unwrap_or(&Value::Null)
}

fn refused(status: StatusCode, body: &Value) -> (u16, &str) {
    (status.as_u16(), body["code"].as_str().unwrap_or_default())
}

#[sqlx::test(migrations = "../../migrations")]
async fn changed_files_become_a_version_and_the_shop_stays(db: PgPool) {
    let c = setup(db).await;
    let live = c.live().await;
    let code = c.read(&live).await;
    assert_eq!(code["revision"]["active"], true);
    assert_eq!(file(&code, PAGE)["text"], "<h1>x</h1>");
    assert_eq!(file(&code, PAGE)["locked"], false);

    let picture = [0x89, b'P', b'N', b'G', 0, 0xff];
    let body = json!({
        "state": code["state"],
        "note": "  A new heading ",
        "files": [
            { "path": PAGE, "text": "<h1>New</h1>" },
            { "path": "src/components/Note.astro", "text": "<p>x</p>" },
            { "path": "public/logo.png", "base64": STANDARD.encode(picture) },
        ],
    });
    let uri = at(&live, "code");
    let send = || c.call(Call::post(&uri, body.clone()).key("one-save"));
    let (status, saved) = send().await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(
        (&saved["change"], &saved["status"], &saved["note"]),
        (&json!("code"), &json!("draft"), &json!("A new heading"))
    );
    assert_eq!(saved["parent_id"], live.as_str());
    assert_eq!(send().await.1["id"], saved["id"], "a retry saves once");

    let id = saved["id"].as_str().unwrap();
    let code = c.read(id).await;
    assert_eq!(code["revision"]["note"], "A new heading");
    assert_eq!(file(&code, PAGE)["text"], "<h1>New</h1>");
    assert_eq!(file(&code, "public/logo.png")["text"], Value::Null);
    let picture_uri = at(id, "code/file?path=public%2Flogo.png");
    let (_, content) = c.call(Call::get(&picture_uri)).await;
    assert_eq!(content["base64"], STANDARD.encode(picture));
    let other = json!({ "path": "public/logo.png", "base64": STANDARD.encode([1; 6]) });
    let (_, next) = c
        .save(id, json!({ "state": code["state"], "files": [other] }))
        .await;
    let next = c.read(next["id"].as_str().unwrap()).await;
    let digest = |code: &Value| file(code, "public/logo.png")["digest"].clone();
    assert_eq!(digest(&code).as_str().map(str::len), Some(64));
    assert_ne!(digest(&code), digest(&next), "same size, another picture");
    assert_eq!(file(&code, PAGE)["digest"], Value::Null);
    let live_code = c.read(&live).await;
    assert_eq!(live_code["revision"]["active"], true);
    assert_eq!(file(&live_code, PAGE)["text"], "<h1>x</h1>");

    c.sql("UPDATE theme_revisions SET status = 'failed' WHERE change = 'code'")
        .await;
    let code = c.read(id).await;
    let (status, saved) = c
        .save(
            id,
            json!({ "state": code["state"], "files": [
                { "path": "src/components/Note.astro" },
                { "path": "src/components/Remark.astro", "text": "<p>x</p>" },
            ] }),
        )
        .await;
    assert_eq!(status, StatusCode::CREATED, "{saved}");
    assert_eq!(saved["note"], Value::Null);
    let code = c.read(saved["id"].as_str().unwrap()).await;
    assert_eq!(file(&code, "src/components/Note.astro"), &Value::Null);
    assert_eq!(file(&code, "src/components/Remark.astro")["size"], 8);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_an_admin_of_the_shop_reaches_its_code(db: PgPool) {
    let c = setup(db).await;
    let live = c.live().await;
    let (code, one, check) = (
        at(&live, "code"),
        at(&live, "code/file?path=theme.tokens.json"),
        at(&live, "code/check"),
    );
    let files = json!([{ "path": PAGE, "text": "x" }]);
    let calls = || {
        [
            Call::get(&code),
            Call::get(&one),
            Call::post(&check, json!({ "files": files })),
            Call::post(&code, json!({ "files": files, "state": "x" })),
        ]
    };
    for call in calls() {
        let (status, _, _) = call.token(&c.clerk).tenant(c.shop.tenant).send(&c.s).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    let mut s = c.s.clone();
    s.theme_builder = Some(builder(Lane::open(9)).await);
    for (call, expected) in calls().into_iter().zip([404, 404, 404, 409]) {
        let call = call.token(&c.stranger).tenant(c.other.tenant);
        let (status, body, _) = call.send(&s).await;
        assert_eq!(status.as_u16(), expected, "{body}");
        assert!(!body.to_string().contains("ff8800"), "{body}");
    }
    let (status, _) = c
        .call(Call::get(&at(&live, "code/file?path=..%2Fsecret")))
        .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn files_outside_the_theme_are_refused_with_every_reason(db: PgPool) {
    let c = setup(db).await;
    let live = c.live().await;
    let state = c.read(&live).await["state"].clone();
    let text = |path: &str| json!({ "path": path, "text": "x" });
    let bytes =
        |path: &str, n: usize| json!({ "path": path, "base64": STANDARD.encode(vec![1u8; n]) });
    let files = json!([
        text("package.json"),
        text("astro.config.mjs"),
        text("../evil"),
        text("/etc/passwd"),
        text("src/pages/index.astro/x"),
        text("theme.tokens.json"),
        text("src/twice.ts"),
        text("src/twice.ts"),
        { "path": "src/big.ts", "text": "x".repeat(256 * 1024 + 1) },
        { "path": "src/none.ts" },
        { "path": "theme.tokens.json" },
        bytes("src/fonts/a.woff2", 1),
        bytes("public/run.js", 1),
        bytes("public/big.png", 2 * 1024 * 1024 + 1),
        { "path": "public/a.png", "base64": "not base64!" },
        { "path": "public/both.png", "base64": "", "text": "" },
    ]);
    let count = files.as_array().unwrap().len();
    let (status, body) = c
        .save(&live, json!({ "state": state, "files": files }))
        .await;
    assert_eq!(refused(status, &body), (422, "invalid_files"));
    let reasons = body["detail"].as_str().unwrap();
    assert_eq!(reasons.lines().count(), count - 1, "{reasons}");
    for (files, code) in [
        (json!([]), "nothing_changed"),
        (
            json!([{ "path": PAGE, "text": "<h1>x</h1>" }]),
            "nothing_changed",
        ),
        (json!([{ "path": PAGE, "content": "x" }]), "invalid_body"),
    ] {
        let (status, body) = c
            .save(&live, json!({ "state": state, "files": files }))
            .await;
        assert_eq!(refused(status, &body), (422, code));
    }
    assert_eq!(c.version("ORDER BY number DESC LIMIT 1").await, live);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_the_sections_every_theme_needs_have_to_stay(db: PgPool) {
    let c = setup(db).await;
    let live = c.live().await;
    let own = ["src/sections/own.astro", "src/sections/custom/own.astro"];
    let needed = "src/sections/hero.astro";
    let added: Vec<Value> = [own[0], own[1], needed]
        .iter()
        .map(|path| json!({ "path": path, "text": "<p>x</p>" }))
        .collect();
    let state = c.read(&live).await["state"].clone();
    let (_, made) = c
        .save(&live, json!({ "state": state, "files": added }))
        .await;
    let id = made["id"].as_str().unwrap();
    let without = |paths: &[&str]| {
        let files: Vec<Value> = paths.iter().map(|path| json!({ "path": path })).collect();
        json!({ "state": state, "files": files })
    };
    let (status, body) = c.save(id, without(&[needed])).await;
    assert_eq!(refused(status, &body), (422, "invalid_files"));
    let (status, body) = c.save(id, without(&own)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_version_too_large_to_be_opened_again_is_not_saved(db: PgPool) {
    let c = setup(db).await;
    let live = c.live().await;
    let state = c.read(&live).await["state"].clone();
    let photos = |from: u64, n: u64| {
        let files: Vec<Value> = (from..from + n)
            .map(|i| json!({ "path": format!("public/{i}.jpg"), "base64": two_megabytes_that_do_not_pack(i) }))
            .collect();
        json!({ "state": state, "files": files })
    };
    let (status, made) = c.save(&live, photos(1, 7)).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let id = made["id"].as_str().unwrap();
    let (status, body) = c.save(id, photos(8, 4)).await;
    assert_eq!(refused(status, &body), (422, "theme_too_large"));
    let size: usize = body["field"].as_str().unwrap().parse().unwrap();
    assert!((20 << 20..23 << 20).contains(&size), "{body}");
    assert_eq!(c.version("ORDER BY number DESC LIMIT 1").await, id);
    c.read(id).await;
}

fn two_megabytes_that_do_not_pack(seed: u64) -> String {
    let mut x = seed;
    let bytes: Vec<u8> = std::iter::repeat_with(|| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x.to_le_bytes()
    })
    .take(2 * 1024 * 1024 / 8)
    .flatten()
    .collect();
    STANDARD.encode(bytes)
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_save_is_refused_once_something_else_was_published(db: PgPool) {
    let c = setup(db).await;
    let live = c.live().await;
    let mut state = c.read(&live).await["state"].clone();
    for published in [
        "INSERT INTO theme_looks (tenant_id, number, revision_id, tokens, created_by)
         SELECT tenant_id, 1, revision_id,
                '{\"colors\": {\"buy\": \"#101010\"}, \"fonts\": {}, \"radius\": {}}', 'x'
         FROM theme_active",
        "WITH new AS (INSERT INTO theme_revisions (id, tenant_id, number, artifact_id, status, created_by)
                      SELECT gen_random_uuid(), tenant_id, 99, artifact_id, 'published', 'x'
                      FROM theme_revisions WHERE number = 1 RETURNING id)
         UPDATE theme_active SET revision_id = new.id FROM new",
    ] {
        c.sql(published).await;
        let change = |state: &Value| json!({ "state": state, "files": [{ "path": PAGE, "text": "mine" }] });
        let (status, body) = c.save(&live, change(&state)).await;
        assert_eq!(refused(status, &body), (409, "theme_changed"));
        state = c.read(&live).await["state"].clone();
        let (status, body) = c.save(&live, change(&state)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let saved = c.read(body["id"].as_str().unwrap()).await;
        assert!(
            file(&saved, "theme.tokens.json")["text"]
                .as_str()
                .unwrap()
                .contains("#101010"),
            "the published look is in the new version"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_ai_edit_nobody_accepted_cannot_go_around_its_review(db: PgPool) {
    let c = setup(db).await;
    let live = c.live().await;
    let state = c.read(&live).await["state"].clone();
    let (_, made) = c
        .save(
            &live,
            json!({ "state": state, "files": [{ "path": PAGE, "text": "x" }] }),
        )
        .await;
    let run = Call::post("/admin/v1/themes/ai-runs", json!({ "prompt": "A bar" }));
    assert_eq!(c.call(run).await.0, StatusCode::ACCEPTED);
    c.sql(
        "UPDATE theme_revisions SET change = 'ai', ai_run_id = (SELECT id FROM ai_theme_runs)
         WHERE change = 'code'",
    )
    .await;
    let (status, body) = c
        .call(Call::get(&at(made["id"].as_str().unwrap(), "code")))
        .await;
    assert_eq!(refused(status, &body), (409, "ai_run_not_accepted"));
}

struct Lane {
    arrived: Semaphore,
    answers: Semaphore,
}

impl Lane {
    fn open(answers: usize) -> Arc<Self> {
        Arc::new(Self {
            arrived: Semaphore::new(0),
            answers: Semaphore::new(answers),
        })
    }
}

async fn builder(lane: Arc<Lane>) -> commerce::themes::ThemeBuilder {
    let answer = move |body: axum::body::Bytes| async move {
        lane.arrived.add_permits(1);
        lane.answers.acquire().await.unwrap().forget();
        let source = archive::read(&body).unwrap();
        let problems: Vec<Value> = source
            .files
            .iter()
            .filter(|(_, bytes)| bytes.starts_with(b"bad"))
            .map(|(path, _)| json!({ "file": path, "line": 1, "column": 2, "message": "no" }))
            .collect();
        axum::Json(json!({ "failures": [], "problems": problems }))
    };
    let app = axum::Router::new().route("/quick-checks", axum::routing::post(answer));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    commerce::themes::ThemeBuilder {
        url: url.parse().unwrap(),
        token: "t".into(),
        http: reqwest::Client::new(),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_check_names_the_line_and_saves_nothing(db: PgPool) {
    let mut c = setup(db).await;
    let live = c.live().await;
    let uri = at(&live, "code/check");
    let check = |text: &str| {
        Call::post(
            &uri,
            json!({ "files": [{ "path": "src/x.ts", "text": text }] }),
        )
    };
    let (status, _) = c.call(check("bad")).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);

    let lane = Lane::open(0);
    c.s.theme_builder = Some(builder(lane.clone()).await);
    let (first, second) = tokio::join!(c.call(check("bad")), async {
        let arrived = tokio::time::timeout(Duration::from_secs(20), lane.arrived.acquire());
        arrived.await.unwrap().unwrap().forget();
        let second = c.call(check("good")).await;
        lane.answers.add_permits(9);
        second
    });
    assert_eq!(refused(second.0, &second.1), (409, "check_in_progress"));
    assert_eq!(first.0, StatusCode::OK);
    assert_eq!(
        first.1["problems"],
        json!([{ "file": "src/x.ts", "line": 1, "column": 2, "message": "no" }])
    );
    let (status, again) = c.call(check("good")).await;
    assert_eq!((status, &again["problems"]), (StatusCode::OK, &json!([])));
    let (status, body) = c
        .call(Call::post(
            &uri,
            json!({ "files": [{ "path": "package.json", "text": "{}" }] }),
        ))
        .await;
    assert_eq!(refused(status, &body), (422, "invalid_files"));
    assert_eq!(c.version("ORDER BY number DESC LIMIT 1").await, live);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_plan_without_theme_code_reads_it_but_does_not_write(db: PgPool) {
    let mut c = setup(db).await;
    c.s.theme_builder = Some(builder(Lane::open(0)).await);
    testkit::subscribed(&c.s.db, c.shop.tenant, "launch").await;
    let live = c.live().await;
    let code = c.read(&live).await;
    let files = json!([{ "path": PAGE, "text": "<h1>New</h1>" }]);
    let save = json!({ "state": code["state"], "files": files });
    let check = json!({ "files": files });
    let archive = archive::write(&archive::Source {
        files: [(PAGE.to_owned(), b"<h1>y</h1>".to_vec())].into(),
    });
    let upload = "/admin/v1/themes/revisions/upload";
    for call in [
        Call::post(&at(&live, "code"), save.clone()),
        Call::post(&at(&live, "code/check"), check),
        Call::post_raw(upload, archive, "application/gzip"),
    ] {
        let (status, body) = c.call(call).await;
        assert_eq!(refused(status, &body), (402, "plan_feature_missing"));
        let missing = json!({ "what": "theme_code", "plan": "grow" });
        assert_eq!(body["plan"], missing);
    }
    testkit::subscribed(&c.s.db, c.shop.tenant, "grow").await;
    let (status, body) = c.save(&live, save).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}
