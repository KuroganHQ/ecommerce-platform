use axum::http::StatusCode;
use commerce::home::Shown;
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::home::{Ctx, setup};
use crate::themes::default_theme;

const PAGES: &str = "/admin/v1/pages";
const START: &str = "/admin/v1/pages/from-template";

fn rich(text: &str) -> Value {
    json!({ "type": "rich_text", "html": format!("<p>{text}</p>") })
}

fn text(cs: &str) -> Value {
    json!({ "id": "page-text", "type": "page_text", "blocks": { "cs": [rich(cs)] } })
}

fn story(id: &str, heading: &str) -> Value {
    json!({
        "id": id, "type": "text_picture",
        "heading": { "cs": heading }, "text": { "cs": "Šijeme doma." },
    })
}

fn input(kind: &str, slug: &str, status: &str, blocks: Value) -> Value {
    json!({
        "kind": kind, "status": status,
        "translations": [{ "locale": "cs", "title": "O nás", "slug": slug, "blocks": blocks }],
    })
}

fn from(date: &str) -> Value {
    json!({ "from": date })
}

fn outline(page: &Value) -> Vec<&str> {
    let sections = page["sections"].as_array().unwrap().iter();
    sections.map(|s| s["id"].as_str().unwrap()).collect()
}

impl Ctx {
    async fn ok(&self, call: Call<'_>, status: StatusCode) -> Value {
        let (got, body) = self.admin(call).await;
        assert_eq!(got, status, "{body}");
        body
    }

    async fn page_of(&self, page: &Value) -> String {
        let made = self
            .ok(Call::post(PAGES, page.clone()), StatusCode::CREATED)
            .await;
        format!("{PAGES}/{}", made["id"].as_str().unwrap())
    }

    async fn sections(&self, page: &str) -> Value {
        self.ok(Call::get(&format!("{page}/sections")), StatusCode::OK)
            .await
    }

    async fn page_draft(&self, page: &str, sections: Value) -> Value {
        let body = json!({ "sections": sections });
        self.ok(
            Call::put(&format!("{page}/sections/draft"), body),
            StatusCode::OK,
        )
        .await["id"]
            .clone()
    }

    async fn try_publish(&self, page: &str, seen: &Value, when: Value) -> Result<Value, String> {
        let body = json!({ "revision": seen, "when": when });
        let (status, body) = self
            .admin(Call::post(&format!("{page}/sections/publish"), body))
            .await;
        if status.is_success() {
            return Ok(body);
        }
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        Err(body["code"].as_str().unwrap().to_owned())
    }

    async fn goes_live(&self, page: &str, when: Value) {
        let seen = self.sections(page).await["revision"].clone();
        self.try_publish(page, &seen, when).await.unwrap();
    }

    async fn publish_page(&self, page: &str, draft: &Value) {
        let mut seen = self.sections(page).await["revision"].clone();
        seen["draft"] = draft.clone();
        self.try_publish(page, &seen, Value::Null).await.unwrap();
    }

    async fn save_page(&self, page: &str, seen: &Value, sections: Value) -> (StatusCode, Value) {
        let body = json!({ "sections": sections, "revision": seen });
        self.admin(Call::put(&format!("{page}/sections/draft"), body))
            .await
    }

    async fn refuses(&self, page: &str, sections: Value, why: &str, field: &str) {
        let body = json!({ "sections": sections });
        let (status, body) = self
            .admin(Call::put(&format!("{page}/sections/draft"), body))
            .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(
            (body["code"].as_str(), body["field"].as_str()),
            (Some(why), Some(field))
        );
    }

    async fn answer(&self, slug: &str, token: Option<String>) -> (StatusCode, Value) {
        let uri = format!("/storefront/v1/pages/cms/{slug}");
        let mut call = Call::get(&uri)
            .header("x-storefront-token", self.shop.token.clone())
            .header("x-market", self.shop.cz.to_string());
        if let Some(token) = token {
            call = call.header("x-preview-token", token);
        }
        let (status, body, _) = call.send(&self.s).await;
        (status, body)
    }

    async fn live_page(&self, slug: &str) -> Value {
        let (status, body) = self.answer(slug, None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn in_draft(&self, slug: &str) -> Value {
        let hour = chrono::Utc::now().timestamp() + 3000;
        let keys = self.s.themes.as_ref().unwrap();
        let token = keys.home_token(self.shop.tenant, Uuid::now_v7(), hour, Shown::DraftOrLive);
        let (status, body) = self.answer(slug, Some(token)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["cache"]["public"], false, "a draft is never cached");
        body
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_page_shows_only_its_text_until_somebody_edits_it(db: PgPool) {
    let c = setup(&db, "page-as-before").await;
    let blocks = json!([{ "type": "heading", "text": "Kdo jsme", "level": 2 }, rich("Rodina.")]);
    let page = c
        .page_of(&input("page", "o-nas", "published", blocks))
        .await;

    let shown = c.live_page("o-nas").await;
    assert_eq!(outline(&shown), ["page-text"]);
    assert_eq!(shown["sections"][0]["type"], "page_text");
    assert_eq!(shown["sections"][0]["blocks"], shown["blocks"]);
    assert_eq!(shown["blocks"][0]["text"], "Kdo jsme");
    assert_eq!(shown["cache"]["max_age"], 300);

    let editor = c.sections(&page).await;
    let nothing = [&editor["revision"]["live"], &editor["revision"]["draft"]];
    assert_eq!(nothing, [&Value::Null; 2]);
    assert_eq!(outline(&editor), ["page-text"]);
    assert_eq!(editor["sections"][0]["blocks"]["cs"][0]["text"], "Kdo jsme");
    assert_eq!(editor["standard"]["title"]["cs"], "O nás");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_published_page_changes_only_when_its_draft_goes_live(db: PgPool) {
    let c = setup(&db, "page-draft").await;
    let first = input("page", "o-nas", "published", json!([rich("Dřív")]));
    let page = c.page_of(&first).await;

    let sections = json!([text("Teď"), story("s-dilna", "Dílna")]);
    let draft = c.page_draft(&page, sections).await;
    assert_eq!(outline(&c.live_page("o-nas").await), ["page-text"]);
    assert_eq!(c.live_page("o-nas").await["blocks"], json!([rich("Dřív")]));
    let read = c.ok(Call::get(&page), StatusCode::OK).await;
    assert_eq!(read["translations"][0]["blocks"], json!([rich("Dřív")]));
    let list = c.ok(Call::get(PAGES), StatusCode::OK).await;
    assert_eq!(list["items"][0]["unpublished_changes"], true);
    assert_eq!(
        list["home"],
        json!({ "updated_at": null, "unpublished_changes": false })
    );

    let seen = c.in_draft("o-nas").await;
    assert_eq!(outline(&seen), ["page-text", "s-dilna"]);
    assert_eq!(seen["blocks"], json!([rich("Teď")]));

    c.publish_page(&page, &draft).await;
    let shown = c.live_page("o-nas").await;
    assert_eq!(outline(&shown), ["page-text", "s-dilna"]);
    assert_eq!(shown["blocks"], json!([rich("Teď")]));
    let read = c.ok(Call::get(&page), StatusCode::OK).await;
    assert_eq!(read["translations"][0]["blocks"], json!([rich("Teď")]));
    let mut again = c.sections(&page).await["revision"].clone();
    again["draft"] = draft;
    let again = c.try_publish(&page, &again, Value::Null).await;
    assert_eq!(again.unwrap_err(), "home_draft_changed");

    let versions = c
        .ok(
            Call::get(&format!("{page}/sections/versions")),
            StatusCode::OK,
        )
        .await;
    let versions = versions["items"].as_array().unwrap();
    assert_eq!(
        versions.len(),
        2,
        "the page before its first change is a version"
    );
    let before = versions[1]["id"].as_str().unwrap();
    let restore = format!("{page}/sections/versions/{before}/restore");
    c.ok(Call::post(&restore, json!({})), StatusCode::NO_CONTENT)
        .await;
    assert_eq!(outline(&c.live_page("o-nas").await), ["page-text"]);
    assert_eq!(c.live_page("o-nas").await["blocks"], json!([rich("Dřív")]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_page_goes_into_the_shop_as_its_draft_shows_it(db: PgPool) {
    let c = setup(&db, "page-new").await;
    let new = json!({ "template": "about", "title": "Naše dílna" });
    let made = c
        .ok(Call::post(START, new.clone()), StatusCode::CREATED)
        .await;
    let page = format!("{PAGES}/{}", made["id"].as_str().unwrap());
    let by_language = |field: &str| {
        let all = made["translations"].as_array().unwrap().iter();
        all.map(|t| t[field].as_str().unwrap().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        by_language("locale"),
        ["cs", "sk"],
        "only the languages of the shop"
    );
    assert_eq!(by_language("title"), ["Naše dílna", "O nás"]);
    assert_eq!(by_language("slug"), ["nase-dilna", "o-nas"]);
    assert_eq!(made["status"], "draft");

    let editor = c.sections(&page).await;
    let story = &editor["draft"]["sections"][1];
    assert_eq!(
        story["heading"],
        json!({ "cs": "Jak jsme začali", "sk": "Ako sme začali" })
    );
    assert_eq!(c.answer("nase-dilna", None).await.0, StatusCode::NOT_FOUND);
    assert_eq!(
        outline(&c.in_draft("nase-dilna").await)[..2],
        ["page-text", "s-story"]
    );

    c.goes_live(&page, from("2999-01-01T08:00:00Z")).await;
    assert_eq!(c.answer("nase-dilna", None).await.0, StatusCode::NOT_FOUND);
    c.goes_live(&page, from("2026-01-01T08:00:00Z")).await;
    assert_eq!(
        outline(&c.live_page("nase-dilna").await)[..2],
        ["page-text", "s-story"]
    );

    let twin = c.ok(Call::post(START, new), StatusCode::CREATED).await;
    assert_eq!(twin["translations"][0]["slug"], "nase-dilna-2");
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_template_can_be_published_as_it_is(db: PgPool) {
    let c = setup(&db, "page-templates").await;
    for template in ["empty", "about", "contact", "landing"] {
        let new = json!({ "template": template, "title": format!("Page {template}") });
        let made = c.ok(Call::post(START, new), StatusCode::CREATED).await;
        let page = format!("{PAGES}/{}", made["id"].as_str().unwrap());
        c.publish_page(&page, &c.sections(&page).await["draft"]["id"])
            .await;
        let shown = c.live_page(&format!("page-{template}")).await;
        assert_eq!(outline(&shown).is_empty(), template == "empty", "{shown}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_hero_opens_a_page_with_the_title_of_the_page(db: PgPool) {
    let c = setup(&db, "page-hero").await;
    let page = c.page_of(&input("page", "akce", "draft", json!([]))).await;
    let hero = json!({ "id": "hero", "type": "hero", "subtitle": { "cs": "Do neděle" } });
    c.refuses(&page, json!([text("Teď"), hero]), "invalid_home", "hero")
        .await;
    let two = json!([text("Teď"), { "id": "s-two", "type": "page_text", "blocks": {} }]);
    c.refuses(&page, two, "invalid_home", "s-two").await;

    let draft = c.page_draft(&page, json!([hero, text("Teď")])).await;
    c.publish_page(&page, &draft).await;
    let shown = c.live_page("akce").await;
    assert_eq!(outline(&shown), ["hero", "page-text"]);
    assert_eq!(shown["sections"][0]["title"], "O nás");
    assert_eq!(
        shown["sections"][0]["image"],
        Value::Null,
        "only the home page takes a product's"
    );
    assert_eq!(shown["title"], "O nás");
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_content_pages_have_sections_and_only_they_have_a_text(db: PgPool) {
    let c = setup(&db, "page-kinds").await;
    let post = c
        .page_of(&input("blog_post", "novinka", "published", json!([])))
        .await;
    let (status, _) = c.admin(Call::get(&format!("{post}/sections"))).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let save = format!("{post}/sections/draft");
    let save = Call::put(&save, json!({ "sections": [] }));
    assert_eq!(c.admin(save).await.0, StatusCode::NOT_FOUND);
    let home = json!({ "hero": {}, "sections": [text("Teď")] });
    let (status, body) = c.admin(Call::put(crate::home::DRAFT, home)).await;
    assert_eq!(
        (status, body["field"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("page-text"))
    );

    let page = c
        .page_of(&input("page", "o-nas", "published", json!([])))
        .await;
    let rival = testkit::storefront::shop(&c.runtime, "page-rival").await;
    testkit::staff(&c.runtime, rival.tenant, "rival", "owner").await;
    let theirs = sign(&claims("rival"));
    let sections = format!("{page}/sections");
    let (save, publish) = (format!("{sections}/draft"), format!("{sections}/publish"));
    let discard = format!("{save}?draft={}", Uuid::now_v7());
    let take_down = format!("{sections}/take-down");
    let nothing = json!({ "live": null, "draft": null });
    let title = json!({ "translations": [{ "locale": "cs", "title": "Cizí" }] });
    let calls = [
        Call::get(&sections),
        Call::put(&save, json!({ "sections": [] })),
        Call::post(&publish, json!({ "revision": nothing })),
        Call::post(&take_down, json!({})),
        Call::patch(&page, title),
        Call::delete(&discard),
    ];
    for call in calls {
        let (status, body, _) = call.token(&theirs).tenant(rival.tenant).send(&c.s).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_text_written_outside_the_editor_keeps_the_other_sections(db: PgPool) {
    let c = setup(&db, "page-outside").await;
    let mut whole = input("page", "o-nas", "published", json!([rich("Dřív")]));
    let page = c.page_of(&whole).await;
    let draft = c
        .page_draft(&page, json!([story("s-dilna", "Dílna"), text("Teď")]))
        .await;
    c.publish_page(&page, &draft).await;
    let read = c.sections(&page).await["revision"].clone();
    let draft = c.page_draft(&page, json!([text("Rozepsané")])).await;

    whole["translations"][0]["title"] = json!("Kdo jsme");
    whole["translations"][0]["blocks"] = json!([rich("Teď")]);
    c.ok(Call::put(&page, whole.clone()), StatusCode::OK).await;
    let editor = c.sections(&page).await;
    assert_eq!(
        editor["revision"]["live"], read["live"],
        "a title is not a change of the text"
    );
    assert_eq!(editor["draft"]["live_changed"], false);

    whole["translations"][0]["blocks"] = json!([rich("Odjinud")]);
    c.ok(Call::put(&page, whole), StatusCode::OK).await;
    let shown = c.live_page("o-nas").await;
    assert_eq!(outline(&shown), ["s-dilna", "page-text"]);
    assert_eq!(shown["blocks"], json!([rich("Odjinud")]));
    let editor = c.sections(&page).await;
    assert_eq!(editor["draft"]["id"], draft, "the draft stays");
    assert_eq!(editor["draft"]["live_changed"], true);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_draft_holds_no_unsafe_html_and_says_which_block_is_wrong(db: PgPool) {
    let c = setup(&db, "page-unsafe").await;
    let page = c.page_of(&input("page", "o-nas", "draft", json!([]))).await;
    let blocks = |block: Value| json!([{ "id": "page-text", "type": "page_text", "blocks": { "cs": [rich("Dobrý"), block] } }]);
    let link = |href: &str| json!({ "type": "button", "label": "Dál", "href": href });
    let bad = blocks(link("javascript:alert(1)"));
    c.refuses(&page, bad, "invalid_href", "page-text.blocks.1.cs")
        .await;
    let theirs = blocks(json!({ "type": "image", "asset_id": Uuid::now_v7() }));
    c.refuses(&page, theirs, "invalid_home_image", "page-text.blocks.1.cs")
        .await;

    let script =
        json!({ "type": "rich_text", "html": "<p onclick=\"x()\">Ahoj</p><script>x()</script>" });
    c.page_draft(&page, blocks(script)).await;
    assert_eq!(c.in_draft("o-nas").await["blocks"][1], rich("Ahoj"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_editor_names_what_the_draft_of_a_page_lacks(db: PgPool) {
    let c = setup(&db, "page-lacks").await;
    let page = c
        .page_of(&input("page", "o-nas", "published", json!([])))
        .await;
    let blog = json!({ "id": "home-blog", "type": "blog" });
    c.page_draft(&page, json!([text("Teď"), blog])).await;
    let editor = c.sections(&page).await;
    let missing = json!([{ "section": "page-text", "locale": "sk" }]);
    assert_eq!(editor["missing_translations"], missing);
    let gaps = editor["empty_sections"].as_array().unwrap();
    assert!(
        gaps.iter()
            .all(|g| g["section"] == "home-blog" && g["reason"] == "no_posts")
    );
    assert_eq!(gaps.len(), 2, "in both markets");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_theme_version_without_sections_on_pages_is_named(db: PgPool) {
    let c = setup(&db, "page-theme").await;
    let page = c
        .page_of(&input("page", "o-nas", "published", json!([])))
        .await;
    let draft = c
        .page_draft(&page, json!([text("Teď"), story("s-dilna", "Dílna")]))
        .await;
    c.publish_page(&page, &draft).await;
    default_theme(&c.s, &c.runtime).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    for sql in [
        "UPDATE platform.theme_artifacts SET sections = '{hero,page_text,text_picture}'",
        "INSERT INTO platform.theme_artifacts (id, kind, sections)
         VALUES (repeat('e', 32), 'theme', '{hero,text_picture}')",
    ] {
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
    }
    let old: Uuid = sqlx::query_scalar(
        "INSERT INTO theme_revisions (tenant_id, number, artifact_id, status, created_by)
         VALUES ($1, 2, repeat('e', 32), 'ready', 'o') RETURNING id",
    )
    .bind(c.shop.tenant)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let detail = c
        .ok(
            Call::get(&format!("/admin/v1/themes/revisions/{old}")),
            StatusCode::OK,
        )
        .await;
    let lost: Vec<_> = detail["lost_on_pages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| &s["id"])
        .collect();
    assert_eq!(lost, ["s-dilna"], "the text itself still shows");
}

#[sqlx::test(migrations = "../../migrations")]
async fn discarding_a_draft_leaves_a_newer_one_alone(db: PgPool) {
    let c = setup(&db, "page-discard").await;
    let page = c
        .page_of(&input("page", "o-nas", "published", json!([rich("Dřív")])))
        .await;
    let mine = c.page_draft(&page, json!([text("Moje")])).await;
    let theirs = c.page_draft(&page, json!([text("Kolegyně")])).await;
    let discard =
        |draft: &Value| format!("{page}/sections/draft?draft={}", draft.as_str().unwrap());

    let (status, body) = c.admin(Call::delete(&discard(&mine))).await;
    assert_eq!(
        (status, body["code"].as_str()),
        (StatusCode::CONFLICT, Some("home_draft_changed"))
    );
    assert_eq!(c.sections(&page).await["draft"]["id"], theirs);
    c.ok(Call::delete(&discard(&theirs)), StatusCode::NO_CONTENT)
        .await;
    assert_eq!(c.sections(&page).await["draft"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_draft_does_not_replace_a_live_text_that_nobody_saw(db: PgPool) {
    let c = setup(&db, "page-newer").await;
    let mut whole = input("page", "o-nas", "published", json!([rich("Dřív")]));
    let page = c.page_of(&whole).await;
    let mut write = async |text: &str| {
        whole["translations"][0]["blocks"] = json!([rich(text)]);
        c.ok(Call::put(&page, whole.clone()), StatusCode::OK).await;
    };
    let draft = c.page_draft(&page, json!([text("Moje")])).await;
    let seen = c.sections(&page).await["revision"].clone();
    write("Kolegyně").await;

    for when in [Value::Null, json!("now"), from("2999-01-01T08:00:00Z")] {
        let refused = c.try_publish(&page, &seen, when).await;
        assert_eq!(refused.unwrap_err(), "home_live_changed");
    }
    assert_eq!(
        c.live_page("o-nas").await["blocks"],
        json!([rich("Kolegyně")])
    );

    let now = c.sections(&page).await;
    assert_eq!(now["draft"]["id"], draft, "the draft waits for an answer");
    c.try_publish(&page, &now["current"], Value::Null)
        .await
        .unwrap();
    assert_eq!(c.live_page("o-nas").await["blocks"], json!([rich("Moje")]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_older_draft_stays_older_when_it_is_opened_and_saved_again(db: PgPool) {
    let c = setup(&db, "page-older").await;
    let mut whole = input("page", "o-nas", "published", json!([rich("Dřív")]));
    let page = c.page_of(&whole).await;
    c.page_draft(&page, json!([text("Moje")])).await;
    whole["translations"][0]["blocks"] = json!([rich("Kolegyně")]);
    c.ok(Call::put(&page, whole), StatusCode::OK).await;

    for (words, names_what_it_saw) in [("Moje, znovu", true), ("Moje, a ještě jednou", false)] {
        let mut seen = c.sections(&page).await["revision"].clone();
        if !names_what_it_saw {
            seen = Value::Null;
        }
        let (status, body) = c.save_page(&page, &seen, json!([text(words)])).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let read = c.sections(&page).await;
        assert_eq!(read["draft"]["live_changed"], true, "after {words}");
        let refused = c.try_publish(&page, &read["revision"], Value::Null).await;
        assert_eq!(refused.unwrap_err(), "home_live_changed", "after {words}");
    }

    let read = c.sections(&page).await;
    let (_, saved) = c
        .save_page(&page, &read["current"], json!([text("Moje platí")]))
        .await;
    let read = c.sections(&page).await;
    assert_eq!(read["draft"]["id"], saved["id"]);
    assert_eq!(
        read["draft"]["live_changed"], false,
        "the person has agreed"
    );
    c.goes_live(&page, Value::Null).await;
    assert_eq!(
        c.live_page("o-nas").await["blocks"],
        json!([rich("Moje platí")])
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn publishing_asks_when_the_page_went_in_or_out_or_to_another_day(db: PgPool) {
    let c = setup(&db, "page-moved").await;
    for (slug, colleague) in [
        ("hned", json!("now")),
        ("jindy", from("2998-01-01T08:00:00Z")),
        ("pryc", Value::Null),
    ] {
        let page = c
            .page_of(&input("page", slug, "draft", json!([rich("Dřív")])))
            .await;
        c.goes_live(&page, from("2999-01-01T08:00:00Z")).await;
        let seen = c.sections(&page).await["revision"].clone();
        if colleague.is_null() {
            let mut whole = input("page", slug, "draft", json!([rich("Dřív")]));
            whole["published_at"] = json!("2999-01-01T08:00:00Z");
            c.ok(Call::put(&page, whole), StatusCode::OK).await;
        } else {
            c.goes_live(&page, colleague).await;
        }

        let without_changes = c.try_publish(&page, &seen, Value::Null).await;
        assert_eq!(without_changes.unwrap_err(), "home_live_changed", "{slug}");
        let (status, body) = c.save_page(&page, &seen, json!([text("Moje")])).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        for opened_again in [false, true] {
            let read = c.sections(&page).await;
            let refused = c.try_publish(&page, &read["revision"], Value::Null).await;
            assert_eq!(
                refused.unwrap_err(),
                "home_live_changed",
                "{slug}, opened again: {opened_again}"
            );
            let (status, body) = c
                .save_page(&page, &read["revision"], json!([text("Moje 2")]))
                .await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        let agreed = c.sections(&page).await["current"].clone();
        c.try_publish(&page, &agreed, Value::Null).await.unwrap();
        let shown = c.answer(slug, None).await.0;
        let expected = if slug == "jindy" {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::OK
        };
        assert_eq!(shown, expected, "{slug}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_title_changes_neither_the_text_nor_whether_the_page_is_in_the_shop(db: PgPool) {
    let c = setup(&db, "page-title").await;
    let page = c
        .page_of(&input("page", "o-nas", "draft", json!([rich("Dřív")])))
        .await;
    c.page_draft(&page, json!([text("Teď")])).await;
    c.goes_live(&page, json!("now")).await;
    let before = c.ok(Call::get(&page), StatusCode::OK).await;
    let change = |texts: Value| Call::patch(&page, json!({ "translations": [texts] }));

    let title = json!({ "locale": "cs", "title": "Kdo jsme", "seo_title": "Dílna v Brně" });
    let after = c.ok(change(title), StatusCode::OK).await;
    for kept in ["status", "published_at", "kind", "image_asset_id"] {
        assert_eq!(after[kept], before[kept], "{kept}");
    }
    let mut expected = before["translations"][0].clone();
    expected["title"] = json!("Kdo jsme");
    expected["seo_title"] = json!("Dílna v Brně");
    assert_eq!(after["translations"], json!([expected]));
    assert_eq!(expected["blocks"], json!([rich("Teď")]));

    let slovak = json!({ "locale": "sk", "title": "Kto sme", "slug": "kto-sme" });
    let after = c.ok(change(slovak), StatusCode::OK).await;
    assert_eq!(after["translations"][0], expected);
    assert_eq!(after["translations"][1]["title"], "Kto sme");
    let gone = json!({ "locale": "sk", "title": "", "slug": "" });
    let after = c.ok(change(gone), StatusCode::OK).await;
    assert_eq!(after["translations"], json!([expected]));

    for (texts, code) in [
        (json!({ "locale": "cs", "title": " " }), "invalid_title"),
        (json!({ "locale": "cs", "slug": "O nás" }), "invalid_slug"),
        (json!({ "locale": "cs", "status": "draft" }), "invalid_body"),
    ] {
        let (status, body) = c.admin(change(texts)).await;
        assert_eq!(
            (status, body["code"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some(code)),
            "{body}"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_page_taken_out_of_the_shop_keeps_its_text_and_its_draft(db: PgPool) {
    let c = setup(&db, "page-down").await;
    let page = c
        .page_of(&input("page", "o-nas", "published", json!([rich("Dřív")])))
        .await;
    let draft = c.page_draft(&page, json!([text("Teď")])).await;
    let down = format!("{page}/sections/take-down");
    let now = c.ok(Call::post(&down, json!({})), StatusCode::OK).await;
    assert_eq!(c.answer("o-nas", None).await.0, StatusCode::NOT_FOUND);
    let read = c.sections(&page).await;
    assert_eq!(read["current"], now);
    assert_eq!(read["draft"]["id"], draft);
    assert_eq!(outline(&read), ["page-text"]);
    let refused = c.try_publish(&page, &read["revision"], Value::Null).await;
    assert_eq!(
        refused.unwrap_err(),
        "home_live_changed",
        "who comes later hears that the page is out"
    );
    c.try_publish(&page, &now, Value::Null).await.unwrap();
    assert_eq!(c.live_page("o-nas").await["blocks"], json!([rich("Teď")]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_first_change_beside_a_newer_text_is_kept_and_asks(db: PgPool) {
    let c = setup(&db, "page-first").await;
    let mut whole = input("page", "o-nas", "published", json!([rich("Dřív")]));
    let page = c.page_of(&whole).await;
    let seen = c.sections(&page).await["revision"].clone();
    whole["translations"][0]["blocks"] = json!([rich("Kolegyně")]);
    c.ok(Call::put(&page, whole), StatusCode::OK).await;

    for what in ["the first change", "my text after the draft was discarded"] {
        let (status, saved) = c.save_page(&page, &seen, json!([text("Moje")])).await;
        assert_eq!(status, StatusCode::OK, "{what}: {saved}");
        let read = c.sections(&page).await;
        assert_eq!(read["draft"]["live_changed"], true, "{what}");
        let refused = c.try_publish(&page, &read["revision"], Value::Null).await;
        assert_eq!(refused.unwrap_err(), "home_live_changed", "{what}");
        assert_eq!(
            c.live_page("o-nas").await["blocks"],
            json!([rich("Kolegyně")])
        );
        let draft = saved["id"].as_str().unwrap();
        let discard = format!("{page}/sections/draft?draft={draft}");
        c.ok(Call::delete(&discard), StatusCode::NO_CONTENT).await;
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_description_tells_only_what_the_market_can_read(db: PgPool) {
    let c = setup(&db, "page-described").await;
    let page = c
        .page_of(&input("page", "o-nas", "published", json!([])))
        .await;
    let mut only_sk = text("Len pre Slovensko.");
    only_sk["markets"] = json!([c.shop.sk]);
    let mut hidden = text("Zatím tajné.");
    hidden["hidden"] = json!(true);
    let hero = json!({ "id": "hero", "type": "hero", "subtitle": { "cs": "Do neděle" } });
    for (sections, described) in [
        (json!([hidden, story("s-dilna", "Dílna")]), ""),
        (json!([only_sk, story("s-dilna", "Dílna")]), ""),
        (json!([hero, hidden]), "Do neděle"),
        (json!([text("Pro všechny.")]), "Pro všechny."),
    ] {
        let draft = c.page_draft(&page, sections).await;
        c.publish_page(&page, &draft).await;
        assert_eq!(c.live_page("o-nas").await["seo"]["description"], described);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_page_that_waits_for_its_day_can_go_live_now(db: PgPool) {
    let c = setup(&db, "page-now").await;
    let page = c
        .page_of(&input("page", "o-nas", "draft", json!([rich("Dřív")])))
        .await;
    for changed in [false, true] {
        if changed {
            c.page_draft(&page, json!([text("Teď")])).await;
        }
        c.goes_live(&page, from("2999-01-01T08:00:00Z")).await;
        assert_eq!(c.answer("o-nas", None).await.0, StatusCode::NOT_FOUND);
        c.goes_live(&page, json!("now")).await;
        c.live_page("o-nas").await;
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_home_page_is_published_and_discarded_as_it_was_seen(db: PgPool) {
    let c = setup(&db, "home-seen").await;
    let hero = |title: &str| json!({ "hero": { "title": { "cs": title } } });
    let mine = c.save(&hero("Moje")).await["draft"].clone();
    let discard =
        |draft: &Value| format!("{}?draft={}", crate::home::DRAFT, draft.as_str().unwrap());
    c.publish(&hero("Dřív")).await;
    c.save(&hero("Moje")).await;

    let (status, _) = c.admin(Call::delete(&discard(&mine))).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "another draft is saved by now"
    );
    let old = c.versions().await[1].clone();
    c.restore(&old).await;
    for words in ["Moje", "Moje, znovu"] {
        let mut save = hero(words);
        save["revision"] = c.editor().await["revision"].clone();
        let saved = c.save(&save).await;
        let read = c.editor().await;
        assert_eq!(read["draft"]["live_changed"], true, "after {words}");
        let body = json!({ "draft": saved["draft"], "revision": read["revision"] });
        c.refused(Call::post(crate::home::PUBLISH, body), "home_live_changed")
            .await;
    }
    let agreed = c.editor().await["current"].clone();
    let body = json!({ "draft": agreed["draft"], "revision": agreed });
    let (status, body) = c.admin(Call::post(crate::home::PUBLISH, body)).await;
    assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
}
