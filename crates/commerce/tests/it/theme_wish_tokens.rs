use std::sync::Arc;

use chrono::Utc;
use commerce::ai::Ai;
use commerce::themes::direct;
use commerce::themes::wish::{self, NewWish, WishAnswer};
use object_store::ObjectStoreExt;
use platform::ai::{Client, Fake};
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::theme_ai_tokens::{Price, calls, shipped_shop, tokens, told};

const HAIKU: Price = Price {
    read: 0.01,
    write: 0.125,
    output: 0.5,
};
const PAGES: &str = "a{background:var(--color-buy);\
     color:oklch(from var(--color-buy) clamp(0, (0.6 - l) * 1000, 1) 0 0)}\
     a:hover{background:var(--color-buy-hover)}";

#[sqlx::test(migrations = "../../migrations")]
async fn a_simple_wish_is_done_with_one_small_call(db: PgPool) {
    let (runtime, storage, shop) = shipped_shop(&db).await;
    let artifact: String = sqlx::query_scalar("SELECT id FROM platform.theme_artifacts")
        .fetch_one(&runtime)
        .await
        .unwrap();
    let module = commerce::themes::object_key(&artifact, "server/entry.mjs");
    storage.private.put(&module, PAGES.into()).await.unwrap();

    let said = |lists: Value| {
        let mut said =
            json!({ "answer": "changes", "colors": [], "fonts": [], "corners": [], "texts": [] });
        for (list, items) in lists.as_object().unwrap() {
            said[list] = items.clone();
        }
        said
    };
    for (what, wish, answer, done) in [
        (
            "buy colour",
            "Zmeň farbu tlačidla Kúpiť na zelenú",
            said(json!({ "colors": [
                { "name": "buy", "value": "#17703e" },
                { "name": "buy-hover", "value": "#105530" },
            ] })),
            true,
        ),
        (
            "headline",
            "Zmeň nadpis na „Jarná kolekcia je tu“",
            said(
                json!({ "texts": [{ "section": "hero", "part": "heading", "language": "cs",
                                     "text": "Jarná kolekcia je tu" }] }),
            ),
            true,
        ),
        (
            "reviews, sorted before the full edit",
            "Presuň recenzie nad popis produktu",
            said(json!({ "answer": "needs_edit" })),
            false,
        ),
    ] {
        let since = Utc::now();
        let template: &'static str = Box::leak(answer.to_string().into());
        let fake = Fake::new([("theme_wish", template)]).unwrap();
        let ai = Ai::fake_with_client(Some(Client::Fake(Arc::new(fake))));
        let input = NewWish {
            wish: wish.into(),
            waiting: None,
        };
        let answer = wish::answer(&runtime, &storage, &ai, shop.tenant, "owner", &input)
            .await
            .unwrap();
        match (&answer, done) {
            (WishAnswer::Changes(change), true) => {
                let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
                let made = direct::publish(&mut tx, "owner", change).await.unwrap();
                direct::undo(&mut tx, "owner", &made).await.unwrap();
                tx.commit().await.unwrap();
            }
            (WishAnswer::NeedsEdit {}, false) => {}
            _ => panic!("{what}: {answer:?}"),
        }
        let calls = calls(&runtime, shop.tenant, "theme_wish", since).await;
        told(what, &calls, &HAIKU);
        assert!(calls.len() == 1 && tokens(&calls) < 4_000, "{calls:?}");
    }
}
