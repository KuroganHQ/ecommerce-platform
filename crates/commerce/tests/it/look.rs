use commerce::experiments::{self, Experiment, NewChange, NewExperiment, Status, ThemeArm};
use commerce::first_steps::{StepGap, StepKind};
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

use crate::experiments::{published_cookie_page, start};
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

    async fn changed(&self, group: &str, key: &str, value: &str) -> NewLook {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await.unwrap();
        let editor = themes::look_editor(&mut tx).await.unwrap();
        let mut look = NewLook {
            revision_id: editor.revision_id,
            version: editor.version,
            tokens: editor.tokens,
        };
        look.tokens[group][key] = json!(value);
        look
    }

    async fn publish(&self, group: &str, key: &str, value: &str) -> Result<(), Error> {
        let look = self.changed(group, key, value).await;
        let mut tx = tenant_tx(&self.runtime, self.tenant).await?;
        themes::publish_look(&mut tx, "o", &look).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn draft(&self, look: NewLook) -> Result<Experiment, Error> {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await?;
        let name = "colours".into();
        let change = NewChange::Look { look };
        let draft = experiments::create(&mut tx, "o", &NewExperiment { name, change }).await?;
        tx.commit().await?;
        Ok(draft)
    }

    async fn started(&self, group: &str, key: &str, value: &str) -> Uuid {
        let look = self.changed(group, key, value).await;
        let id = self.draft(look).await.unwrap().id;
        start(&self.runtime, self.tenant, id).await.unwrap();
        id
    }

    async fn stop(&self, id: Uuid) {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await.unwrap();
        experiments::stop(&mut tx, "o", id).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn promote(&self, id: Uuid) -> Result<(), Error> {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await?;
        experiments::promote(&mut tx, "o", id).await?;
        tx.commit().await?;
        Ok(())
    }

    async fn test(&self, id: Uuid) -> Experiment {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await.unwrap();
        let tests = experiments::list(&mut tx).await.unwrap();
        tests.into_iter().find(|e| e.id == id).unwrap()
    }

    async fn locked_by_look_test(&self) -> Option<bool> {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await.unwrap();
        let editor = themes::look_editor(&mut tx).await.unwrap();
        editor.theme_test.map(|test| test.look_test)
    }

    async fn arm(&self) -> Option<ThemeArm> {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await.unwrap();
        experiments::running(&mut tx)
            .await
            .unwrap()
            .unwrap()
            .theme_arm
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

    async fn point_at(&self, revision: Uuid) {
        let mut tx = tenant_tx(&self.runtime, self.tenant).await.unwrap();
        sqlx::query("UPDATE theme_active SET revision_id = $1")
            .bind(revision)
            .execute(&mut *tx)
            .await
            .unwrap();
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
async fn a_look_from_before_the_ink_on_dark_chrome_keeps_its_own_colour_there(db: PgPool) {
    let c = setup(&db, "look-ink").await;
    c.publish("colors", "card", "#fdf6e3").await.unwrap();
    let mut next = tokens("#2448c9", "#575b63");
    next["colors"]["panel-ink"] = json!("#ffffff");
    c.default_theme(SECOND, &next).await;
    assert_eq!(c.live().await["colors"]["panel-ink"], "#fdf6e3");

    c.publish("colors", "panel-ink", "#ffffff").await.unwrap();
    c.publish("colors", "card", "#f4ead0").await.unwrap();
    assert_eq!(c.live().await["colors"]["panel-ink"], "#ffffff");
    c.restore(2).await.unwrap();
    assert_eq!(c.live().await["colors"]["panel-ink"], "#fdf6e3");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_copy_of_the_standard_theme_has_every_value_of_it(db: PgPool) {
    let c = setup(&db, "look-reset").await;
    let mut own = tokens("#005500", "#333333");
    own["colors"]["card"] = json!("#fdf6e3");
    own["colors"]["brand"] = json!("#123456");
    c.artifact(CUSTOM, &own).await;
    let custom = revision(&c.runtime, c.tenant, 9, "ready", Some(CUSTOM)).await;
    c.publish_theme(custom).await;
    c.publish("radius", "md", "2px").await.unwrap();

    let mut next = tokens("#2448c9", "#575b63");
    next["colors"]["panel-ink"] = json!("#ffffff");
    c.default_theme(SECOND, &next).await;

    let mut source = Source::default();
    source
        .files
        .insert("theme.tokens.json".into(), archive::tokens_file(&own));
    let bytes = PutPayload::from(archive::write(&source));
    let key = Path::from("theme-sources/x.tar.gz");
    c.storage.private.put(&key, bytes).await.unwrap();
    let mut tx = tenant_tx(&c.runtime, c.tenant).await.unwrap();
    let fork = themes::fork(&mut tx, &c.storage, "o").await.unwrap();
    let reset = themes::reset(&mut tx, &c.storage, "o").await.unwrap();
    tx.commit().await.unwrap();
    let mut expected = tokens("#005500", "#333333");
    expected["colors"]["card"] = json!("#fdf6e3");
    expected["colors"]["panel-ink"] = json!("#fdf6e3");
    expected["radius"]["md"] = json!("2px");
    assert_eq!(c.source_tokens(reset.id).await, expected);
    assert_eq!(c.source_tokens(fork.id).await, expected);
}

#[sqlx::test(migrations = "../../migrations")]
async fn colours_published_on_the_standard_theme_are_a_look_of_ones_own(db: PgPool) {
    let c = setup(&db, "look-steps").await;
    let mut tx = tenant_tx(&c.runtime, c.tenant).await.unwrap();
    sqlx::query(
        "WITH logo AS (INSERT INTO assets (tenant_id, status, key) VALUES ($1, 'ready', 'logo')
                       RETURNING tenant_id, id)
         INSERT INTO email_settings (tenant_id, logo_asset_id, logo_in_shop)
         SELECT tenant_id, id, true FROM logo",
    )
    .bind(c.tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let gap = async || {
        let domains = platform::config::DomainConfig::from_env(platform::config::AppEnv::Dev);
        let mut tx = tenant_tx(&c.runtime, c.tenant).await.unwrap();
        let todo = commerce::todo::todo(
            &mut tx,
            &Default::default(),
            &domains.unwrap(),
            &Default::default(),
        )
        .await;
        let steps = todo.unwrap().first_steps;
        let brand = steps.into_iter().find(|s| s.kind == StepKind::Brand);
        brand.unwrap().gap
    };
    assert_eq!(
        gap().await,
        Some(StepGap::Look),
        "the look of every new shop"
    );
    c.publish("colors", "buy", "#1d6b35").await.unwrap();
    assert_eq!(gap().await, None);
    c.default_theme(SECOND, &tokens("#2448c9", "#575b63")).await;
    assert_eq!(gap().await, None, "a new standard theme keeps the look");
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
async fn a_sale_tint_is_checked_only_in_a_theme_that_puts_text_on_it(db: PgPool) {
    let c = setup(&db, "look-tint").await;
    let mut tinted = tokens("#2448c9", "#575b63");
    tinted["colors"]["sale"] = json!("#c22a2f");
    tinted["colors"]["sale-wash"] = json!("#fcecea");
    c.default_theme(SECOND, &tinted).await;
    c.publish("colors", "sale-wash", "#d9534f").await.unwrap();
    c.publish("colors", "sale", "#b3261e").await.unwrap();
    c.publish("colors", "sale-wash", "#fcecea").await.unwrap();

    c.artifact(CUSTOM, &tinted).await;
    let chosen = revision(&c.runtime, c.tenant, 98, "ready", Some(CUSTOM)).await;
    let edited = revision(&c.runtime, c.tenant, 99, "ready", Some(CUSTOM)).await;
    for (id, change, preset, parent) in [
        (chosen, "preset", Some("trh"), None),
        (edited, "upload", None, Some(chosen)),
    ] {
        let mut tx = tenant_tx(&c.runtime, c.tenant).await.unwrap();
        sqlx::query(
            "UPDATE theme_revisions SET change = $2, preset = $3, parent_id = $4 WHERE id = $1",
        )
        .bind(id)
        .bind(change)
        .bind(preset)
        .bind(parent)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    for id in [chosen, edited] {
        c.point_at(id).await;
        let refused = c.publish("colors", "sale-wash", "#d9534f").await;
        assert_eq!(refused.unwrap_err().code(), "unreadable_look");
    }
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
    assert_eq!(c.locked_by_look_test().await, Some(false));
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

#[sqlx::test(migrations = "../../migrations")]
async fn a_look_that_could_not_be_published_or_changes_nothing_is_not_tested(db: PgPool) {
    let c = setup(&db, "look-ab-refused").await;
    let stale = c.changed("colors", "buy", "#7a1f1f").await;
    c.publish("radius", "md", "4px").await.unwrap();
    for (look, code) in [
        (stale, "look_changed"),
        (
            c.changed("colors", "muted-foreground", "#aaaaaa").await,
            "unreadable_look",
        ),
        (
            c.changed("fonts", "sans", "Comic Sans MS").await,
            "invalid_look",
        ),
        (c.changed("radius", "md", "4px").await, "nothing_to_test"),
    ] {
        assert_eq!(c.draft(look).await.unwrap_err().code(), code);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_look_test_carries_its_change_to_the_theme_version_that_goes_live(db: PgPool) {
    let c = setup(&db, "look-ab-theme").await;
    published_cookie_page(&c.runtime, c.tenant).await;
    c.started("colors", "buy", "#7a1f1f").await;

    let next = tokens("#005500", "#333333");
    c.default_theme(SECOND, &next).await;

    assert_eq!(c.live().await, next, "the control");
    assert_eq!(
        c.arm().await,
        Some(ThemeArm {
            arm: "variant".into(),
            artifact: SECOND.into(),
            look: Some(tokens("#7a1f1f", "#333333")),
            look_test: true,
        })
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_running_look_test_locks_the_look_for_staff_and_for_older_winners(db: PgPool) {
    let c = setup(&db, "look-ab-lock").await;
    published_cookie_page(&c.runtime, c.tenant).await;
    let older = c.started("radius", "md", "2px").await;
    c.stop(older).await;
    c.started("colors", "buy", "#7a1f1f").await;

    let refused = c.publish("radius", "md", "4px").await.unwrap_err();
    assert_eq!(refused.code(), "theme_test_running");
    assert_eq!(c.locked_by_look_test().await, Some(true));
    let refused = c.promote(older).await.unwrap_err();
    assert_eq!(refused.code(), "theme_test_running");
    assert_eq!(c.test(older).await.promoted_at, None);
    assert_eq!(c.live().await, tokens("#2448c9", "#575b63"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_winner_taken_over_late_leaves_later_changes_of_the_look(db: PgPool) {
    let c = setup(&db, "look-ab-late").await;
    published_cookie_page(&c.runtime, c.tenant).await;
    let id = c.started("colors", "buy", "#7a1f1f").await;
    c.stop(id).await;
    c.publish("radius", "md", "4px").await.unwrap();

    c.promote(id).await.unwrap();
    let mut expected = tokens("#7a1f1f", "#575b63");
    expected["radius"]["md"] = json!("4px");
    assert_eq!(c.live().await, expected);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_tested_look_is_checked_again_at_its_start_and_when_it_wins(db: PgPool) {
    let c = setup(&db, "look-ab-recheck").await;
    published_cookie_page(&c.runtime, c.tenant).await;
    let grey = c.changed("colors", "muted-foreground", "#707070").await;
    let draft = c.draft(grey).await.unwrap().id;
    c.publish("colors", "card", "#dddddd").await.unwrap();
    let refused = start(&c.runtime, c.tenant, draft).await.unwrap_err();
    assert_eq!(refused.code(), "unreadable_look");
    assert_eq!(c.test(draft).await.status, Status::Draft);

    c.restore(1).await.unwrap();
    start(&c.runtime, c.tenant, draft).await.unwrap();
    let mut darker = tokens("#2448c9", "#333333");
    darker["colors"]["card"] = json!("#dddddd");
    c.artifact(CUSTOM, &darker).await;
    let version = revision(&c.runtime, c.tenant, 9, "ready", Some(CUSTOM)).await;
    c.publish_theme(version).await;
    let refused = c.promote(draft).await.unwrap_err();
    assert_eq!(refused.code(), "unreadable_look");
    assert_eq!(c.test(draft).await.status, Status::Running);
    assert_eq!(c.live().await, darker);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_look_test_that_starts_waits_for_the_theme_version_that_is_going_live(db: PgPool) {
    let c = setup(&db, "look-ab-race").await;
    published_cookie_page(&c.runtime, c.tenant).await;
    let grey = c.changed("colors", "muted-foreground", "#707070").await;
    let draft = c.draft(grey).await.unwrap().id;
    let mut darker = tokens("#2448c9", "#333333");
    darker["colors"]["card"] = json!("#dddddd");
    c.artifact(CUSTOM, &darker).await;
    let version = revision(&c.runtime, c.tenant, 9, "ready", Some(CUSTOM)).await;

    let mut publishing = tenant_tx(&c.runtime, c.tenant).await.unwrap();
    themes::publish(&mut publishing, "o", version)
        .await
        .unwrap();
    let starting = tokio::spawn({
        let c = c.clone();
        async move { start(&c.runtime, c.tenant, draft).await }
    });
    wait_until_blocked(&db, &starting, 1).await;
    publishing.commit().await.unwrap();

    let refused = starting.await.unwrap().unwrap_err();
    assert_eq!(refused.code(), "unreadable_look");
    assert_eq!(c.test(draft).await.status, Status::Draft);
}
