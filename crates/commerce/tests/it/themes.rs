//! WP23 theme revisions against a real Postgres as the runtime role: fork → builder callbacks
//! → preview → publish → rollback, token edits, uploads, tenant isolation, maintenance.

use chrono::Utc;
use commerce::home::Shown;
use commerce::storefront::PublicUrls;
use commerce::tenancy;
use commerce::themes::archive::{self, Source};
use commerce::themes::{self, StatusUpdate, ThemeKeys};
use object_store::path::Path;
use object_store::{ObjectStoreExt, PutPayload};
use platform::db::tenant_tx;
use platform::storage::Storage;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

const DEFAULT: &str = "d0000000000000000000000000000000";

fn keys() -> ThemeKeys {
    ThemeKeys::new(&[42u8; 32])
}

fn tokens(buy: &str) -> Value {
    json!({ "colors": { "buy": buy }, "fonts": { "sans": "system-ui" }, "radius": { "md": "0.5rem" } })
}

fn default_source() -> Source {
    let mut s = Source::default();
    s.files.insert(
        "theme.tokens.json".into(),
        archive::tokens_file(&tokens("#ff8800")),
    );
    s.files.insert(
        "src/pages/index.astro".into(),
        b"<h1>Default</h1>\n".to_vec(),
    );
    s.files.insert("package.json".into(), b"{}\n".to_vec());
    s
}

/// A minimal artifact that satisfies `check_artifact` (the edge verifies the real content
/// address; these ids are arbitrary).
fn artifact(id: &str, buy: &str) -> Vec<(String, Vec<u8>)> {
    let manifest = json!({
        "schema": 1, "id": id, "kind": "theme",
        "runtime": { "compatibility_date": "2026-09-21", "compatibility_flags": [],
                     "main": "entry.mjs", "modules": ["entry.mjs"] },
        "assets": { "/_astro/app.js": { "sha256": "00", "size": 2 } },
        "tokens": tokens(buy),
        "csp": { "script_hashes": [], "style_hashes": [] }
    });
    vec![
        (
            "manifest.json".into(),
            serde_json::to_vec(&manifest).unwrap(),
        ),
        ("server/entry.mjs".into(), b"export default {}".to_vec()),
        ("client/_astro/app.js".into(), b"1;".to_vec()),
    ]
}

/// The default artifact + its source, published for every tenant (what `make theme-build` does).
async fn publish_default(runtime: &PgPool, storage: &Storage) {
    themes::register_artifact(
        runtime,
        storage,
        DEFAULT,
        themes::ArtifactKind::Theme,
        None,
        artifact(DEFAULT, "#ff8800"),
    )
    .await
    .unwrap();
    let key = "theme-sources/default/abc.tar.gz";
    storage
        .private
        .put(
            &Path::from(key),
            PutPayload::from(archive::write(&default_source())),
        )
        .await
        .unwrap();
    sqlx::query("UPDATE platform.theme_artifacts SET source_key = $2 WHERE id = $1")
        .bind(DEFAULT)
        .bind(key)
        .execute(runtime)
        .await
        .unwrap();
    themes::publish_default(runtime, "platform", DEFAULT)
        .await
        .unwrap();
}

/// What the builder does for a revision: building → artifact → checking → ready.
async fn build(
    runtime: &PgPool,
    storage: &Storage,
    shop: &Shop,
    id: Uuid,
    artifact_id: &str,
    buy: &str,
) -> themes::CheckSpec {
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    let spec = themes::build_spec(&mut tx, storage, &keys(), id)
        .await
        .unwrap();
    assert_eq!(spec.astro_key_hex.len(), 64);
    themes::builder_status(
        &mut tx,
        id,
        &StatusUpdate {
            status: "building".into(),
            checks: json!({}),
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let check = themes::attach_artifact(
        runtime,
        storage,
        &keys(),
        shop.tenant,
        id,
        artifact_id,
        artifact(artifact_id, buy),
        Utc::now(),
    )
    .await
    .unwrap();
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    for name in ["home-mobile", "product-desktop"] {
        themes::store_screenshot(&mut tx, storage, id, name, b"\x89PNG\r\n\x1a\nfake")
            .await
            .unwrap();
    }
    themes::builder_status(
        &mut tx,
        id,
        &StatusUpdate { status: "ready".into(), checks: json!({ "failures": [], "screenshots": ["home-mobile", "product-desktop", "../x"] }) },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    check
}

async fn active_artifact(runtime: &PgPool, host: &str) -> Option<String> {
    tenancy::resolve_host(runtime, host)
        .await
        .unwrap()
        .unwrap()
        .theme_artifact
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_artifact_keeps_the_sections_its_theme_renders(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let storage = testkit::memory_storage();
    let old = "0123456789abcdef0123456789abcdef";
    let new = "fedcba9876543210fedcba9876543210";
    let mut files = artifact(new, "#ff8800");
    let mut manifest: Value = serde_json::from_slice(&files[0].1).unwrap();
    manifest["sections"] = json!(["blog", "hero"]);
    files[0].1 = serde_json::to_vec(&manifest).unwrap();
    for (id, files) in [(old, artifact(old, "#ff8800")), (new, files)] {
        themes::register_artifact(
            &runtime,
            &storage,
            id,
            themes::ArtifactKind::Theme,
            None,
            files,
        )
        .await
        .unwrap();
    }
    let stored: Vec<Option<Vec<String>>> =
        sqlx::query_scalar("SELECT sections FROM platform.theme_artifacts ORDER BY id")
            .fetch_all(&runtime)
            .await
            .unwrap();
    assert_eq!(stored, [None, Some(vec!["blog".into(), "hero".into()])]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn previews_stay_on_the_platforms_address(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let storage = testkit::memory_storage();
    let a = testkit::storefront::shop(&runtime, "alpha").await;
    publish_default(&runtime, &storage).await;
    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    sqlx::query("UPDATE platform.domains SET is_primary = false WHERE tenant_id = $1")
        .bind(a.tenant)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO platform.domains (hostname, tenant_id, market_id, is_primary, verified_at,
                                       certificate_at)
         VALUES ('www.alpha.example', $1, $2, true, now(), now())",
    )
    .bind(a.tenant)
    .bind(a.cz)
    .execute(&mut *tx)
    .await
    .unwrap();
    let fork = themes::fork(&mut tx, &storage, "owner").await.unwrap();
    tx.commit().await.unwrap();
    let built = "a0000000000000000000000000000001";
    let check = build(&runtime, &storage, &a, fork.id, built, "#ff8800").await;
    assert_eq!(check.preview_host, "preview-2--alpha.localhost");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_version_is_checked_for_the_texts_of_the_sections_it_renders(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let storage = testkit::memory_storage();
    let shop = testkit::storefront::shop(&runtime, "alpha").await;
    publish_default(&runtime, &storage).await;
    for (id, sections, expected) in [
        ("a0000000000000000000000000000001", json!(null), json!({})),
        (
            "a0000000000000000000000000000002",
            json!(["for_you", "hero", "text_picture"]),
            json!({
                "hero heading": 1, "hero text": 1, "hero button": 1,
                "text_picture heading": 4, "text_picture text": 16, "text_picture button": 4,
            }),
        ),
    ] {
        let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
        let fork = themes::fork(&mut tx, &storage, "owner").await.unwrap();
        let building = StatusUpdate {
            status: "building".into(),
            checks: json!({}),
        };
        themes::builder_status(&mut tx, fork.id, &building)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let mut files = artifact(id, "#ff8800");
        let mut manifest: Value = serde_json::from_slice(&files[0].1).unwrap();
        manifest["sections"] = sections;
        files[0].1 = serde_json::to_vec(&manifest).unwrap();
        let now = Utc::now();
        let check = themes::attach_artifact(
            &runtime,
            &storage,
            &keys(),
            shop.tenant,
            fork.id,
            id,
            files,
            now,
        )
        .await
        .unwrap();

        let mut counted: std::collections::BTreeMap<String, usize> = Default::default();
        for text in &check.home_texts {
            let part = json!(text.part);
            let name = format!("{} {}", text.section, part.as_str().unwrap());
            *counted.entry(name).or_default() += 1;
        }
        let counted = json!(counted);
        assert_eq!(counted, expected);
        let shown = |token| keys().verify_preview(shop.tenant, token, now.timestamp());
        assert_eq!(shown(&check.home_token).unwrap().home, Shown::Limits);
        assert_eq!(shown(&check.preview_token).unwrap().home, Shown::Live);
    }
    let picture = format!("media/{}/home-limits.avif", shop.tenant);
    assert!(storage.public.head(&Path::from(picture)).await.is_ok());
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_a_shop_with_nothing_for_sale_is_checked_without_a_purchase(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let storage = testkit::memory_storage();
    let shop = testkit::storefront::shop(&runtime, "alpha").await;
    publish_default(&runtime, &storage).await;
    for (sql, id, nothing_for_sale, pages) in [
        (
            "UPDATE price_intervals SET valid_to = now() WHERE valid_to IS NULL",
            "a0000000000000000000000000000001",
            true,
            1,
        ),
        (
            "UPDATE price_intervals SET valid_to = NULL",
            "a0000000000000000000000000000002",
            false,
            3,
        ),
        (
            "DELETE FROM category_translations WHERE locale = 'cs'",
            "a0000000000000000000000000000003",
            false,
            1,
        ),
    ] {
        let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        let fork = themes::fork(&mut tx, &storage, "owner").await.unwrap();
        tx.commit().await.unwrap();
        let check = build(&runtime, &storage, &shop, fork.id, id, "#ff8800").await;
        assert_eq!(check.nothing_for_sale, nothing_for_sale, "{sql}");
        assert_eq!(check.pages.len(), pages, "{sql}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn fork_build_preview_publish_rollback(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let storage = testkit::memory_storage();
    let a = testkit::storefront::shop(&runtime, "alpha").await;
    let b = testkit::storefront::shop(&runtime, "beta").await;
    publish_default(&runtime, &storage).await;
    assert_eq!(
        active_artifact(&runtime, "alpha.localhost")
            .await
            .as_deref(),
        Some(DEFAULT)
    );

    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    let fork = themes::fork(&mut tx, &storage, "owner").await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        (fork.number, fork.status.as_str(), fork.change.as_str()),
        (2, "draft", "fork")
    );
    assert!(fork.has_source && fork.parent_id.is_some());

    // The builder: preview host + pages come from the tenant's own catalog.
    let built = "a0000000000000000000000000000001";
    let check = build(&runtime, &storage, &a, fork.id, built, "#ff8800").await;
    assert_eq!(check.preview_host, "preview-2--alpha.localhost");
    assert_eq!(
        check.pages,
        vec!["/".to_owned(), "/c/trika".into(), format!("/p/{}", a.slug)]
    );
    assert!(!check.nothing_for_sale);

    // Preview: token-bound to tenant + revision (+ number in the host).
    let now = Utc::now();
    let site = themes::resolve_preview(
        &runtime,
        &keys(),
        &check.preview_host,
        &check.preview_token,
        now,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(site.site.theme_artifact.as_deref(), Some(built));
    assert_eq!(site.site.tenant_id, a.tenant);
    assert!(site.site.retained_artifacts.is_empty());
    for (host, token) in [
        ("preview-1--alpha.localhost", check.preview_token.as_str()),
        ("preview-2--beta.localhost", check.preview_token.as_str()),
        ("preview-2--alpha.localhost", "0.0.0"),
        ("alpha.localhost", check.preview_token.as_str()),
    ] {
        assert!(
            themes::resolve_preview(&runtime, &keys(), host, token, now)
                .await
                .unwrap()
                .is_none(),
            "{host}"
        );
    }
    // Expired.
    let later = now + chrono::Duration::seconds(themes::PREVIEW_TTL_SECS + 1);
    assert!(
        themes::resolve_preview(
            &runtime,
            &keys(),
            &check.preview_host,
            &check.preview_token,
            later
        )
        .await
        .unwrap()
        .is_none()
    );

    // Detail: failures, tokens, only allowlisted screenshots (presigned).
    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    let detail = themes::detail(
        &mut tx,
        &storage,
        &PublicUrls::default(),
        fork.id,
        Utc::now(),
    )
    .await
    .unwrap();
    assert_eq!(detail.revision.status, "ready");
    assert_eq!(detail.tokens.unwrap()["colors"]["buy"], "#ff8800");
    assert_eq!(
        detail
            .screenshots
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["home-mobile", "product-desktop"]
    );
    assert!(detail.screenshots[0].url.contains("theme-shots"));
    let link = themes::preview_link(
        &mut tx,
        &keys(),
        &commerce::storefront::PublicUrls {
            scheme: "http".into(),
            port: Some(8080),
            ..Default::default()
        },
        fork.id,
        now,
    )
    .await
    .unwrap();
    assert!(
        link.url
            .starts_with("http://preview-2--alpha.localhost:8080/?preview_token="),
        "{}",
        link.url
    );

    // Publish: atomic pointer switch; the default revision is superseded.
    let published = themes::publish(&mut tx, "owner", fork.id).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        (published.status.as_str(), published.active),
        ("published", true)
    );
    assert_eq!(
        active_artifact(&runtime, "alpha.localhost")
            .await
            .as_deref(),
        Some(built)
    );
    assert_eq!(
        active_artifact(&runtime, "beta.localhost").await.as_deref(),
        Some(DEFAULT)
    );

    // A custom tenant no longer follows new defaults (A30); beta does.
    let next_default = "d0000000000000000000000000000002";
    themes::register_artifact(
        &runtime,
        &storage,
        next_default,
        themes::ArtifactKind::Theme,
        None,
        artifact(next_default, "#000000"),
    )
    .await
    .unwrap();
    let changed = themes::publish_default(&runtime, "platform", next_default)
        .await
        .unwrap();
    assert_eq!(changed, vec![b.tenant]);
    assert_eq!(
        active_artifact(&runtime, "alpha.localhost")
            .await
            .as_deref(),
        Some(built)
    );

    // Rollback to revision #1 (superseded default): alpha follows the default again.
    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    let list = themes::list(&mut tx).await.unwrap();
    let first = list.iter().find(|r| r.number == 1).unwrap();
    assert_eq!(first.status, "superseded");
    let rolled = themes::publish(&mut tx, "owner", first.id).await.unwrap();
    assert_eq!(rolled.status, "published");
    let list = themes::list(&mut tx).await.unwrap();
    assert_eq!(
        list.iter().find(|r| r.id == fork.id).unwrap().status,
        "superseded"
    );
    assert_eq!(list.iter().filter(|r| r.active).count(), 1);
    tx.commit().await.unwrap();
    assert_eq!(
        active_artifact(&runtime, "alpha.localhost")
            .await
            .as_deref(),
        Some(DEFAULT)
    );
    // The rolled-back custom artifact stays retained for old pages (A22).
    let resolved = tenancy::resolve_host(&runtime, "alpha.localhost")
        .await
        .unwrap()
        .unwrap();
    assert!(resolved.retained_artifacts.contains(&built.to_owned()));

    // Tenant isolation: beta can neither see nor publish alpha's revision.
    let mut tx = tenant_tx(&runtime, b.tenant).await.unwrap();
    assert_eq!(
        themes::publish(&mut tx, "x", fork.id)
            .await
            .unwrap_err()
            .code(),
        "not_found"
    );
    assert!(
        themes::list(&mut tx)
            .await
            .unwrap()
            .iter()
            .all(|r| r.id != fork.id)
    );
    assert_eq!(
        themes::detail(
            &mut tx,
            &storage,
            &PublicUrls::default(),
            fork.id,
            Utc::now()
        )
        .await
        .unwrap_err()
        .code(),
        "not_found"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn uploads_and_limits(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let storage = testkit::memory_storage();
    let a = testkit::storefront::shop(&runtime, "alpha").await;

    // No default source yet: a clear conflict.
    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    assert_eq!(
        themes::fork(&mut tx, &storage, "o")
            .await
            .unwrap_err()
            .code(),
        "default_source_missing"
    );
    tx.rollback().await.unwrap();
    publish_default(&runtime, &storage).await;

    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    themes::fork(&mut tx, &storage, "o").await.unwrap();

    // Uploads: validated at the boundary with reasons.
    let mut evil = default_source();
    evil.files.insert("node_modules/x.js".into(), b"x".to_vec());
    let err = themes::upload(&mut tx, &storage, "o", &archive::write(&evil))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "invalid_archive");
    assert!(err.to_string().contains("node_modules/x.js"), "{err}");
    let up = themes::upload(&mut tx, &storage, "o", &archive::write(&default_source()))
        .await
        .unwrap();
    assert_eq!(up.change, "upload");
    let spec = themes::build_spec(&mut tx, &storage, &keys(), up.id)
        .await
        .unwrap();
    assert!(spec.check_stage.is_none() && spec.full_check.is_none());

    // At most 3 builds in flight per tenant.
    let _third = themes::fork(&mut tx, &storage, "o").await.unwrap();
    assert_eq!(
        themes::fork(&mut tx, &storage, "o")
            .await
            .unwrap_err()
            .code(),
        "builds_in_progress"
    );

    // Nothing unbuilt can be published or previewed; the status machine is enforced.
    assert_eq!(
        themes::publish(&mut tx, "o", up.id)
            .await
            .unwrap_err()
            .code(),
        "not_publishable"
    );
    let urls = commerce::storefront::PublicUrls::default();
    assert_eq!(
        themes::preview_link(&mut tx, &keys(), &urls, up.id, Utc::now())
            .await
            .unwrap_err()
            .code(),
        "not_built"
    );
    let ready = StatusUpdate {
        status: "ready".into(),
        checks: json!({}),
    };
    assert_eq!(
        themes::builder_status(&mut tx, up.id, &ready)
            .await
            .unwrap_err()
            .code(),
        "invalid_transition"
    );
    let failed = StatusUpdate {
        status: "failed".into(),
        checks: json!({ "failures": ["lint: foreign fetch"] }),
    };
    let f = themes::builder_status(&mut tx, up.id, &failed)
        .await
        .unwrap();
    assert_eq!(f.failures, vec!["lint: foreign fetch".to_owned()]);
    assert_eq!(
        themes::publish(&mut tx, "o", up.id)
            .await
            .unwrap_err()
            .code(),
        "not_publishable"
    );
    tx.commit().await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_version_made_with_the_old_colour_form_can_still_go_live(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let storage = testkit::memory_storage();
    let a = testkit::storefront::shop(&runtime, "alpha").await;
    publish_default(&runtime, &storage).await;

    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    let old = themes::fork(&mut tx, &storage, "o").await.unwrap().id;
    sqlx::query("UPDATE theme_revisions SET change = 'tokens' WHERE id = $1")
        .bind(old)
        .execute(&mut *tx)
        .await
        .unwrap();
    let waiting = themes::build_spec(&mut tx, &storage, &keys(), old)
        .await
        .unwrap();
    assert_eq!(waiting.change, "tokens");
    sqlx::query("UPDATE theme_revisions SET status = 'ready', artifact_id = $2 WHERE id = $1")
        .bind(old)
        .bind(DEFAULT)
        .execute(&mut *tx)
        .await
        .unwrap();
    let live = themes::publish(&mut tx, "o", old).await.unwrap();
    assert_eq!(
        (live.change.as_str(), live.status.as_str()),
        ("tokens", "published")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn maintenance_expires_builds_and_collects_artifacts(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let storage = testkit::memory_storage();
    let a = testkit::storefront::shop(&runtime, "alpha").await;
    publish_default(&runtime, &storage).await;

    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    let kept = themes::fork(&mut tx, &storage, "o").await.unwrap();
    let dropped = themes::fork(&mut tx, &storage, "o").await.unwrap();
    let stuck = themes::fork(&mut tx, &storage, "o").await.unwrap();
    tx.commit().await.unwrap();
    let (keep_id, drop_id) = (
        "a0000000000000000000000000000001",
        "a0000000000000000000000000000002",
    );
    build(&runtime, &storage, &a, kept.id, keep_id, "#111111").await;
    build(&runtime, &storage, &a, dropped.id, drop_id, "#222222").await;
    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    themes::publish(&mut tx, "o", kept.id).await.unwrap();
    tx.commit().await.unwrap();
    // `dropped` failed long ago; `stuck` has not moved for an hour; everything is old.
    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    sqlx::query("UPDATE theme_revisions SET status = 'failed', status_changed_at = now() - interval '30 days' WHERE id = $1")
        .bind(dropped.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    sqlx::query(
        "UPDATE theme_revisions SET status_changed_at = now() - interval '1 hour' WHERE id = $1",
    )
    .bind(stuck.id)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    sqlx::query("UPDATE platform.theme_artifacts SET created_at = now() - interval '30 days'")
        .execute(&db)
        .await
        .unwrap();
    // More than one GC batch of even older, still referenced artifacts must not starve the
    // orphan (they are excluded up front, not retried against the foreign key).
    sqlx::query(
        "INSERT INTO platform.theme_artifacts (id, kind, created_at)
         SELECT lpad(to_hex(g), 32, 'e'), 'theme', now() - interval '60 days'
         FROM generate_series(1, 205) g",
    )
    .execute(&db)
    .await
    .unwrap();
    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    sqlx::query(
        "INSERT INTO theme_revisions (tenant_id, number, artifact_id, origin, status, created_by)
         SELECT $1, 1000 + g, lpad(to_hex(g), 32, 'e'), 'default', 'superseded', 't'
         FROM generate_series(1, 205) g",
    )
    .bind(a.tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let report = themes::maintenance(&runtime, &storage).await.unwrap();
    assert_eq!(report.expired_builds, 1);
    assert_eq!(report.released_revisions, 1);
    assert_eq!(report.deleted_artifacts, vec![drop_id.to_owned()]);
    // Referenced (published, superseded default, channel) artifacts and their files stay.
    for id in [DEFAULT, keep_id] {
        assert!(themes::artifact_exists(&runtime, id).await.unwrap(), "{id}");
        storage
            .private
            .head(&themes::object_key(id, "server/entry.mjs"))
            .await
            .unwrap();
    }
    assert!(!themes::artifact_exists(&runtime, drop_id).await.unwrap());
    assert!(
        storage
            .private
            .head(&themes::object_key(drop_id, "manifest.json"))
            .await
            .is_err()
    );
    let mut tx = tenant_tx(&runtime, a.tenant).await.unwrap();
    let stuck = themes::detail(
        &mut tx,
        &storage,
        &PublicUrls::default(),
        stuck.id,
        Utc::now(),
    )
    .await
    .unwrap()
    .revision;
    assert_eq!(stuck.status, "failed");
    assert!(stuck.failures[0].contains("did not finish"));
    let dropped = themes::detail(
        &mut tx,
        &storage,
        &PublicUrls::default(),
        dropped.id,
        Utc::now(),
    )
    .await
    .unwrap()
    .revision;
    assert_eq!(dropped.artifact_id, None);
    // Idempotent.
    tx.commit().await.unwrap();
    assert_eq!(
        themes::maintenance(&runtime, &storage).await.unwrap(),
        Default::default()
    );
}
