use commerce::themes::archive::{self, Source};
use commerce::themes::{self, ArtifactKind, NewLook};
use object_store::path::Path;
use object_store::{ObjectStoreExt, PutPayload};
use platform::Error;
use platform::db::{TenantTx, tenant_tx};
use platform::storage::Storage;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::tenancy::wait_until_blocked;
use crate::theme_arms::revision;

const FIRST: &str = "d0000000000000000000000000000001";
const SECOND: &str = "d0000000000000000000000000000002";
const CUSTOM: &str = "c0000000000000000000000000000001";

fn tokens(buy: &str, text: &str) -> Value {
    json!({
        "colors": { "buy": buy, "card": "#ffffff", "muted-foreground": text },
        "fonts": { "sans": "system-ui, sans-serif" },
        "radius": { "md": "8px" },
    })
}

#[derive(Clone)]
struct Ctx {
    runtime: PgPool,
    storage: Storage,
    tenant: Uuid,
}

async fn setup(db: &PgPool, slug: &str) -> Ctx {
    let runtime = testkit::runtime_pool(db, 4).await;
    let c = Ctx {
        tenant: testkit::storefront::shop(&runtime, slug).await.tenant,
        storage: testkit::memory_storage(),
        runtime,
    };
    c.default_theme(FIRST, &tokens("#2448c9", "#575b63")).await;
    c
}

impl Ctx {
    async fn artifact(&self, id: &str, tokens: &Value) {
        let files = vec![("manifest.json".to_owned(), b"{}".to_vec())];
        let theme = ArtifactKind::Theme;
        themes::register_artifact(&self.runtime, &self.storage, id, theme, Some(tokens), files)
            .await
            .unwrap();
    }

    async fn default_theme(&self, id: &str, tokens: &Value) {
        self.artifact(id, tokens).await;
        let mut source = Source::default();
        source
            .files
            .insert("theme.tokens.json".into(), archive::tokens_file(tokens));
        let key = format!("theme-sources/default/{id}.tar.gz");
        let bytes = PutPayload::from(archive::write(&source));
        self.storage
            .private
            .put(&Path::from(key.as_str()), bytes)
            .await
            .unwrap();
        sqlx::query("UPDATE platform.theme_artifacts SET source_key = $2 WHERE id = $1")
            .bind(id)
            .bind(key)
            .execute(&self.runtime)
            .await
            .unwrap();
        themes::publish_default(&self.runtime, "platform", id)
            .await
            .unwrap();
    }

    async fn live(&self) -> Value {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await.unwrap();
        themes::active_tokens(&mut tx).await.unwrap().unwrap()
    }

    async fn publish(&self, group: &str, key: &str, value: &str) -> Result<(), Error> {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await?;
        let editor = themes::look_editor(&mut tx).await?;
        let mut look = NewLook {
            revision_id: editor.revision_id,
            version: editor.version,
            tokens: editor.tokens,
        };
        look.tokens[group][key] = json!(value);
        themes::publish_look(&mut tx, "o", &look).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn restore(&self, number: i32) -> Result<(), Error> {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await?;
        let versions = themes::look_versions(&mut tx).await?;
        let version = versions.iter().find(|v| v.number == number).unwrap();
        themes::restore_look(&mut tx, "o", version.id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn publish_theme(&self, id: Uuid) {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await.unwrap();
        themes::publish(&mut tx, "o", id).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn start_test(&self, theme: Option<Uuid>) -> TenantTx {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await.unwrap();
        sqlx::query(
            "UPDATE experiments SET status = 'stopped', stop_reason = 'manual'
             WHERE status = 'running'",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO experiments (tenant_id, name, version, arms, theme_arm,
                                      theme_revision_id, status, started_at)
             VALUES ($1, 'exp', (SELECT count(*) + 1 FROM experiments), $2, $3, $4, 'running',
                     now())",
        )
        .bind(self.tenant)
        .bind(json!([
            { "key": "control", "weight": 50, "config": {} },
            { "key": "variant", "weight": 50, "config": {} },
        ]))
        .bind(theme.map(|_| "variant"))
        .bind(theme)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx
    }

    async fn source_tokens(&self, revision: Uuid) -> Value {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await.unwrap();
        let bytes = themes::source_archive(&mut tx, &self.storage, revision)
            .await
            .unwrap();
        let source = archive::read(&bytes).unwrap();
        archive::parse_tokens(&source.files["theme.tokens.json"]).unwrap()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_default_theme_keeps_the_look_the_shop_published(db: PgPool) {
    let c = setup(&db, "look-default").await;
    c.publish("colors", "buy", "#7a1f1f").await.unwrap();
    let chosen = c.live().await;

    let mut next = tokens("#005500", "#333333");
    next["colors"]["ribbon"] = json!("#abcdef");
    c.default_theme(SECOND, &next).await;

    let mut expected = chosen;
    expected["colors"]["ribbon"] = json!("#abcdef");
    assert_eq!(c.live().await, expected);
}

#[sqlx::test(migrations = "../../migrations")]
async fn each_theme_version_comes_with_its_own_look(db: PgPool) {
    let c = setup(&db, "look-versions").await;
    c.publish("colors", "buy", "#7a1f1f").await.unwrap();
    let before = c.live().await;
    let first = {
        let mut tx = tenant_tx(&c.runtime, c.tenant).await.unwrap();
        themes::look_editor(&mut tx).await.unwrap().revision_id
    };

    let own = tokens("#005500", "#333333");
    c.artifact(CUSTOM, &own).await;
    let custom = revision(&c.runtime, c.tenant, 9, "ready", Some(CUSTOM)).await;
    c.publish_theme(custom).await;
    assert_eq!(c.live().await, own);

    c.restore(2).await.unwrap();
    assert_eq!(c.live().await, before, "an earlier look on the new version");
    c.publish("radius", "md", "0").await.unwrap();

    c.publish_theme(first).await;
    assert_eq!(c.live().await, before);
}

#[sqlx::test(migrations = "../../migrations")]
async fn copies_of_the_theme_start_from_the_published_look(db: PgPool) {
    let c = setup(&db, "look-sources").await;
    c.publish("colors", "buy", "#7a1f1f").await.unwrap();
    let look = c.live().await;

    let mut tx = tenant_tx(&c.runtime, c.tenant).await.unwrap();
    let fork = themes::fork(&mut tx, &c.storage, "o").await.unwrap();
    let reset = themes::reset(&mut tx, &c.storage, "o").await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(c.source_tokens(fork.id).await, look);
    assert_eq!(c.source_tokens(reset.id).await, look);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_old_unreadable_pair_blocks_only_changes_to_its_own_colours(db: PgPool) {
    let c = setup(&db, "look-old-pair").await;
    c.default_theme(SECOND, &tokens("#2448c9", "#aaaaaa")).await;

    c.publish("radius", "md", "4px").await.unwrap();
    for (key, value) in [("muted-foreground", "#999999"), ("card", "#eeeeee")] {
        let refused = c.publish("colors", key, value).await.unwrap_err();
        assert_eq!(refused.code(), "unreadable_look", "{key}");
    }
    c.publish("colors", "muted-foreground", "#333333")
        .await
        .unwrap();
    c.restore(1).await.unwrap();
    assert_eq!(c.live().await, tokens("#2448c9", "#aaaaaa"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_whole_theme_test_locks_the_look_and_other_tests_do_not(db: PgPool) {
    let c = setup(&db, "look-test").await;
    c.publish("radius", "md", "4px").await.unwrap();
    c.artifact(CUSTOM, &tokens("#005500", "#333333")).await;
    let variant = revision(&c.runtime, c.tenant, 9, "ready", Some(CUSTOM)).await;
    c.start_test(None).await.commit().await.unwrap();
    c.publish("radius", "md", "6px").await.unwrap();

    c.start_test(Some(variant)).await.commit().await.unwrap();
    let refused = c.publish("radius", "md", "2px").await.unwrap_err();
    assert_eq!(refused.code(), "theme_test_running");
    assert_eq!(c.restore(1).await.unwrap_err().code(), "theme_test_running");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_look_waits_for_a_theme_test_that_is_starting(db: PgPool) {
    let c = setup(&db, "look-test-race").await;
    c.publish("radius", "md", "4px").await.unwrap();
    let before = c.live().await;
    c.artifact(CUSTOM, &tokens("#005500", "#333333")).await;
    let variant = revision(&c.runtime, c.tenant, 9, "ready", Some(CUSTOM)).await;

    let starting = c.start_test(Some(variant)).await;
    let publish = tokio::spawn({
        let c = c.clone();
        async move { c.publish("radius", "md", "2px").await }
    });
    wait_until_blocked(&db, &publish, 1).await;
    starting.commit().await.unwrap();

    let refused = publish.await.unwrap().map_err(|e| e.code());
    assert_eq!(refused, Err("theme_test_running"));
    assert_eq!(c.live().await, before);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_buy_label_is_judged_in_the_grey_it_has_near_its_turning_point(db: PgPool) {
    let c = setup(&db, "look-label").await;
    for grey in ["#a53ef8", "#bf12ed", "oklch(0.5995 0.1 250)"] {
        let refused = c.publish("colors", "buy", grey).await.unwrap_err();
        assert_eq!(refused.code(), "unreadable_look", "{grey}");
    }
    for clear in ["oklch(0.45 0.1 250)", "oklch(80% 0.1 90)"] {
        c.publish("colors", "buy", clear).await.unwrap();
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_colour_no_screen_colour_matches_is_refused(db: PgPool) {
    let c = setup(&db, "look-gamut").await;
    for outside in ["oklch(0.45 0.4 150)", "oklch(1.4 0 0)", "oklch(140% 0 0)"] {
        let refused = c.publish("colors", "buy", outside).await.unwrap_err();
        assert_eq!(refused.code(), "invalid_look", "{outside}");
    }

    c.default_theme(SECOND, &tokens("oklch(0.45 0.4 150)", "#575b63"))
        .await;
    c.publish("radius", "md", "4px").await.unwrap();
    c.publish("colors", "card", "oklch(1 0 0)").await.unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_line_break_in_a_theme_file_does_not_get_into_a_look(db: PgPool) {
    let c = setup(&db, "look-line-break").await;
    let file = tokens("oklch(0.35\r\n0.1 25)", "#575b63");
    c.default_theme(SECOND, &file).await;

    c.publish("radius", "md", "4px").await.unwrap();
    assert_eq!(c.live().await["colors"]["buy"], "oklch(0.35 0.1 25)");
    c.restore(1).await.unwrap();
    assert_eq!(c.live().await["colors"]["buy"], "oklch(0.35 0.1 25)");
}
