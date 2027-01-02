//! Test helpers shared across crates (dev-dependency only).
//!
//! `#[sqlx::test]` hands tests a pool connected as `app_owner` (it creates the per-test
//! database). Application code runs as `app_runtime`, so tests that exercise RLS or grants use
//! [`runtime_pool`], which switches every connection to that role.

// Test support code: panicking on setup failures is the desired behaviour.
#![allow(clippy::unwrap_used)]

pub mod catalog;
pub mod pricing;
pub mod smtp;
pub mod sns;
pub mod storefront;

use std::sync::Arc;

use object_store::memory::InMemory;
use platform::config::S3Config;
use platform::storage::Storage;
use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, Executor, PgPool};
use uuid::Uuid;

/// The list of points the way Česká pošta publishes it: a ZIP with one file in Windows-1250.
pub fn balikovna_list(csv: &str) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("ZV_BALIKOVNY.csv", options).unwrap();
    let (text, _, _) = encoding_rs::WINDOWS_1250.encode(csv);
    std::io::Write::write_all(&mut zip, &text).unwrap();
    zip.finish().unwrap().into_inner()
}

/// Object storage that is always reachable and starts empty. Presigned URLs point at
/// `http://s3.test` (signing needs no server); media URLs at `http://media.test/`.
pub fn memory_storage() -> Storage {
    let cfg = S3Config::from_lookup(&|k| {
        Some(
            match k {
                "S3_ENDPOINT" => "http://s3.test",
                "S3_ACCESS_KEY_ID" => "test",
                "S3_SECRET_ACCESS_KEY" => "test-secret",
                "S3_BUCKET_PUBLIC" => "public",
                "S3_BUCKET_PRIVATE" => "private",
                "MEDIA_BASE_URL" => "http://media.test/",
                _ => return None,
            }
            .to_owned(),
        )
    })
    .unwrap();
    let s3 = Storage::s3(&cfg).unwrap();
    Storage {
        public: Arc::new(InMemory::new()),
        private: Arc::new(InMemory::new()),
        ..s3
    }
}

/// A pool on the same test database whose connections run as `app_runtime`
/// (`app_owner` may `SET ROLE app_runtime`, see docker/postgres/init-roles.sh).
pub async fn runtime_pool(owner: &PgPool, max_connections: u32) -> PgPool {
    PgPoolOptions::new()
        .max_connections(max_connections)
        .after_connect(|conn, _| {
            Box::pin(async move {
                conn.execute("SET ROLE app_runtime").await?;
                Ok(())
            })
        })
        .connect_with((*owner.connect_options()).clone())
        .await
        .unwrap()
}

/// Inserts an active tenant with a default `cz` market; returns `(tenant_id, market_id)`.
pub async fn tenant(runtime: &PgPool, slug: &str) -> (Uuid, Uuid) {
    let tenant_id: Uuid = sqlx::query_scalar(
        "INSERT INTO platform.tenants (slug, name) VALUES ($1, $1) RETURNING id",
    )
    .bind(slug)
    .fetch_one(runtime)
    .await
    .unwrap();
    let mut tx = platform::db::tenant_tx(runtime, tenant_id).await.unwrap();
    let market_id: Uuid = sqlx::query_scalar(
        "INSERT INTO markets (tenant_id, code, name, country_codes, currency, default_locale, locales, is_default)
         VALUES ($1, 'cz', 'Česko', '{CZ}', 'CZK', 'cs', '{cs}', true) RETURNING id",
    )
    .bind(tenant_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (tenant_id, market_id)
}

pub async fn until_waiting(owner: &PgPool, sessions: i64) {
    for _ in 0..200 {
        let waiting: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity
             WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(owner)
        .await
        .unwrap();
        if waiting >= sessions {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("{sessions} sessions never waited for a lock");
}

/// Puts the tenant on a trial of 30 days, like a shop somebody signed up for.
pub async fn on_trial(runtime: &PgPool, tenant_id: Uuid) {
    sqlx::query(
        "UPDATE platform.tenants SET plan = 'trial', trial_ends_at = now() + interval '30 days'
         WHERE id = $1",
    )
    .bind(tenant_id)
    .execute(runtime)
    .await
    .unwrap();
}

/// Puts the tenant on a paid plan (`launch`, `grow` or `scale`).
pub async fn subscribed(runtime: &PgPool, tenant_id: Uuid, plan: &str) {
    on_trial(runtime, tenant_id).await;
    sqlx::query(
        "INSERT INTO platform.subscriptions (tenant_id, stripe_customer_id, plan, status)
         VALUES ($1, $3, $2, 'active')
         ON CONFLICT (tenant_id) DO UPDATE SET plan = $2, status = 'active'",
    )
    .bind(tenant_id)
    .bind(plan)
    .bind(format!("cus_{tenant_id}"))
    .execute(runtime)
    .await
    .unwrap();
}

/// A shop whose trial and grace are over, with nobody paying. The caller turns billing on.
pub async fn closed(runtime: &PgPool, tenant_id: Uuid) {
    sqlx::query(
        "WITH unpaid AS (DELETE FROM platform.subscriptions WHERE tenant_id = $1)
         UPDATE platform.tenants SET plan = 'trial', trial_ends_at = now() - interval '14 days'
         WHERE id = $1",
    )
    .bind(tenant_id)
    .execute(runtime)
    .await
    .unwrap();
}

/// Adds `user_id` to the tenant's staff with `role`.
pub async fn staff(runtime: &PgPool, tenant_id: Uuid, user_id: &str, role: &str) {
    let mut tx = platform::db::tenant_tx(runtime, tenant_id).await.unwrap();
    sqlx::query(
        "INSERT INTO staff_members (tenant_id, user_id, email, role) VALUES ($1, $2, $3, $4)",
    )
    .bind(tenant_id)
    .bind(user_id)
    .bind(format!("{user_id}@example.test"))
    .bind(role)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

/// A Meilisearch client for tests that must not reach one (nothing listens on port 1).
pub fn dead_meili() -> commerce::search::Meili {
    commerce::search::Meili::new(
        reqwest::Client::new(),
        "http://127.0.0.1:1".parse().unwrap(),
        "unused".into(),
        std::time::Duration::from_secs(1),
    )
}

/// The real Meilisearch of `make test-search` with the worker's admin key (`MEILI_URL`,
/// `MEILI_ADMIN_KEY`), for `#[ignore]`d search integration tests. Index names contain the
/// test's tenant UUID, so tests never share an index.
pub fn meili() -> commerce::search::Meili {
    meili_with("MEILI_ADMIN_KEY")
}

/// Like [`meili`] with the API's search-only key (`MEILI_SEARCH_KEY`): queries in tests run
/// with the same permissions as in production (A27).
pub fn meili_search() -> commerce::search::Meili {
    meili_with("MEILI_SEARCH_KEY")
}

fn meili_with(key_var: &str) -> commerce::search::Meili {
    let url = std::env::var("MEILI_URL").expect("MEILI_URL (run via `make test-search`)");
    let key = std::env::var(key_var).expect("Meilisearch key (run via `make test-search`)");
    commerce::search::Meili::new(
        reqwest::Client::new(),
        url.parse().unwrap(),
        key,
        std::time::Duration::from_secs(30),
    )
}

/// Recreates a `migrations = false` test's database without any migration: the server of
/// `scripts/with-test-db.sh` hands out databases that already have them all.
pub async fn unmigrated(db: &PgPool) {
    let name = db.connect_options().get_database().unwrap().to_owned();
    let url = std::env::var("DATABASE_URL").unwrap();
    let mut server = sqlx::PgConnection::connect(&url).await.unwrap();
    for sql in [
        format!(r#"DROP DATABASE "{name}" WITH (FORCE)"#),
        format!(r#"CREATE DATABASE "{name}" TEMPLATE template0"#),
    ] {
        server.execute(sqlx::AssertSqlSafe(sql)).await.unwrap();
    }
}
