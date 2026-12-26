use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use commerce::ai::Ai;
use commerce::themes::ai_edit::RunDetail;
use commerce::themes::archive::Source;
use commerce::themes::wish::{self, NewWish};
use platform::ai::{Client, Fake};
use platform::db::tenant_tx;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::theme_ai::{end_turn, request, scripted, setup_with, spawn_builder, step, tool_turn};

const PRODUCT: &str = "src/pages/p/[slug].astro";
const REVIEWS: &str = "src/components/Reviews.astro";

fn shipped_theme() -> Source {
    fn add(source: &mut Source, root: &Path, dir: &Path) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().to_str().unwrap();
            if [
                "node_modules",
                "dist",
                ".astro",
                ".wrangler",
                "test",
                "vitest.config.ts",
            ]
            .contains(&name)
            {
                continue;
            }
            if path.is_dir() {
                add(source, root, &path);
            } else {
                source
                    .files
                    .insert(name.to_owned(), std::fs::read(&path).unwrap());
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../themes/conversion");
    let mut source = Source::default();
    add(&mut source, &root, &root);
    source
}

fn check_file(name: &str, path: &str, expectation: &str) -> (&'static str, Value) {
    let content = format!(
        "import {{ expect, test }} from \"@playwright/test\";\n\n\
         test(\"{name}\", async ({{ page }}) => {{\n  \
         await page.goto(\"{path}\");\n  {expectation}\n}});\n"
    );
    (
        "write_file",
        json!({ "path": "checks/ai-edit.spec.ts", "content": content }),
    )
}

fn replace(path: &str, old: &str, new: &str) -> (&'static str, Value) {
    (
        "replace_in_file",
        json!({ "path": path, "old_text": old, "new_text": new }),
    )
}

#[derive(Clone)]
struct Script {
    reads: &'static [&'static str],
    edits: Vec<(&'static str, Value)>,
    page: &'static str,
    says: &'static str,
}

fn agent(script: &Script, together: bool) -> Ai {
    let Script {
        reads,
        edits,
        page,
        says,
    } = script.clone();
    scripted(
        move |messages| match messages.iter().filter(|m| m["role"] == "assistant").count() {
            0 => {
                let reads: Vec<_> = reads
                    .iter()
                    .map(|path| ("read_file", json!({ "path": path })))
                    .collect();
                tool_turn(&reads)
            }
            1 if !edits.is_empty() => {
                let mut calls = edits.clone();
                if together {
                    calls.push(("run_checks", json!({ "page": page })));
                }
                tool_turn(&calls)
            }
            2 if !together => tool_turn(&[("quick_check", json!({}))]),
            3 if !together => tool_turn(&[("run_checks", json!({ "page": page }))]),
            _ => end_turn(says),
        },
    )
}

struct Used {
    calls: usize,
    tokens: i64,
    usd: f64,
}

async fn used(runtime: &PgPool, tenant: Uuid, feature: &str, since: DateTime<Utc>) -> Used {
    let mut tx = tenant_tx(runtime, tenant).await.unwrap();
    let calls: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT input_tokens, output_tokens FROM ai_usage WHERE feature = $1 AND at >= $2
         ORDER BY at",
    )
    .bind(feature)
    .bind(since)
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    let (read, write, output) = if feature == "theme_edit" {
        (0.2, 5.0, 20.0)
    } else {
        (0.01, 0.125, 0.5)
    };
    let mut usd = 0.0;
    let mut cached = 0;
    for (input, said) in &calls {
        usd += cached as f64 * read + (input - cached) as f64 * write + *said as f64 * output;
        cached = *input;
    }
    Used {
        calls: calls.len(),
        tokens: calls.iter().map(|(input, said)| input + said).sum(),
        usd: usd / 1e6,
    }
}

fn told(what: &str, used: &Used) {
    let Used { calls, tokens, usd } = used;
    println!("{what}: {calls} calls, {tokens} tokens, ${usd:.4}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_tokens_of_typical_requests(db: PgPool) {
    let theme = shipped_theme();
    let (runtime, storage, shop) = setup_with(&db, &theme).await;
    sqlx::query("UPDATE platform.theme_artifacts SET tokens = $1, sections = $2")
        .bind(serde_json::from_slice::<Value>(&theme.files["theme.tokens.json"]).unwrap())
        .bind(
            [
                "hero",
                "categories",
                "products",
                "for_you",
                "blog",
                "text_picture",
            ]
            .map(String::from),
        )
        .execute(&runtime)
        .await
        .unwrap();
    let builder = spawn_builder(
        runtime.clone(),
        storage.clone(),
        shop.tenant,
        Arc::new(|_, _| true),
    );
    let run = async |script: &Script, together: bool, prompt: &str, on: Option<&RunDetail>| {
        let since = Utc::now();
        let input = request(prompt, on);
        let ai = agent(script, together);
        let done = step(&runtime, &storage, &ai, shop.tenant, &input).await;
        assert!(
            ["succeeded", "unchanged"].contains(&done.run.status.as_str()),
            "{:?}",
            done.run.error
        );
        assert!(done.steps.iter().all(|s| s.ok || s.tool == "quick_check"));
        let used = used(&runtime, shop.tenant, "theme_edit", since).await;
        assert_eq!(used.tokens, done.run.tokens);
        (done, used)
    };
    let sorted = async |wish: &str, said: Value| {
        let since = Utc::now();
        let template: &'static str = Box::leak(said.to_string().into());
        let fake = Fake::new([("theme_wish", template)]).unwrap();
        let ai = Ai::fake_with_client(Some(Client::Fake(Arc::new(fake))));
        let input = NewWish {
            wish: wish.into(),
            waiting: None,
        };
        wish::answer(&runtime, &storage, &ai, shop.tenant, "owner", &input)
            .await
            .unwrap();
        used(&runtime, shop.tenant, "theme_wish", since).await
    };

    let colour = "Zmeň farbu tlačidla Kúpiť na zelenú";
    let small = sorted(
        colour,
        json!({ "answer": "changes", "fonts": [], "corners": [], "texts": [], "colors": [
            { "name": "buy", "value": "#17703e" }, { "name": "buy-hover", "value": "#105530" }
        ]}),
    )
    .await;
    told("buy colour, small call only", &small);
    assert!(small.calls == 1 && small.tokens < 4_000);
    let edit = Script {
        reads: &["theme.tokens.json"],
        edits: vec![
            replace(
                "theme.tokens.json",
                "\"buy\": \"#2448c9\"",
                "\"buy\": \"#17703e\"",
            ),
            replace(
                "theme.tokens.json",
                "\"buy-hover\": \"#1c3aa8\"",
                "\"buy-hover\": \"#105530\"",
            ),
            check_file(
                "the buy button is green",
                "/p/x",
                "await expect(page.getByRole(\"button\", { name: /Do košíku/ })).toHaveCSS(\"background-color\", \"rgb(23, 112, 62)\");",
            ),
        ],
        page: "product",
        says: "The buy button is now dark green on every page and in the checkout. Pointing at it makes it a shade darker.",
    };
    for (together, most) in [(false, 32_000), (true, 19_000)] {
        let (_, used) = run(&edit, together, colour, None).await;
        told(
            &format!("buy colour, full edit, together: {together}"),
            &used,
        );
        assert!(used.tokens < most);
    }

    let headline = "Zmeň nadpis na „Jarná kolekcia je tu“";
    let small = sorted(
        headline,
        json!({ "answer": "changes", "colors": [], "fonts": [], "corners": [], "texts": [
            { "section": "hero", "part": "heading", "language": "cs", "text": "Jarná kolekcia je tu" }
        ]}),
    )
    .await;
    told("headline, small call only", &small);
    assert!(small.calls == 1 && small.tokens < 4_000);
    let refusal = Script {
        reads: &[
            "src/pages/index.astro",
            "src/sections/hero.astro",
            "src/variants/home/panels/hero.astro",
        ],
        edits: vec![],
        page: "home",
        says: "The headline of the home page is the shop's own text, so I changed nothing in the theme. You can change it under Online store > Home page.",
    };
    let (_, used) = run(&refusal, true, headline, None).await;
    told("headline, full edit", &used);

    let line = "    <Reviews reviews={page.reviews} shop={shop} />\n";
    let details = "    <ProductDetails product={p} shop={shop} />\n";
    let reviews = Script {
        reads: &[PRODUCT, REVIEWS, "src/components/ProductDetails.astro"],
        edits: vec![
            replace(
                PRODUCT,
                &format!("{details}{line}"),
                &format!("{line}{details}"),
            ),
            check_file(
                "reviews stand above the description",
                "/p/x",
                "const top = async (id: string) => (await page.locator(id).boundingBox())?.y ?? 0;\n  expect(await top(\"#reviews\")).toBeLessThan(await top(\"#pd-description\"));",
            ),
        ],
        page: "product",
        says: "Reviews now stand right under the buy button, above the description, on a phone and on a computer. Everything else on the product page stayed as it was.",
    };
    let stars = Script {
        reads: &[
            PRODUCT,
            REVIEWS,
            "src/styles/global.css",
            "checks/ai-edit.spec.ts",
        ],
        edits: vec![
            replace(
                PRODUCT,
                "class=\"text-3xl md:text-[2.5rem]\"",
                "class=\"text-4xl md:text-[3rem]\"",
            ),
            check_file(
                "reviews stand above the description and the name is larger",
                "/p/x",
                "await expect(page.getByRole(\"heading\", { level: 1 })).toHaveCSS(\"font-size\", \"36px\");",
            ),
        ],
        page: "product",
        says: "The name of the product is larger, and the reviews stay above the description.",
    };
    let move_reviews = "Presuň recenzie nad popis produktu";
    let small = sorted(
        move_reviews,
        json!({ "answer": "needs_edit", "colors": [], "fonts": [], "corners": [], "texts": [] }),
    )
    .await;
    told("move reviews, sorted first", &small);
    for (together, most, most_next) in [(false, 46_000, 59_000), (true, 29_000, 37_000)] {
        let (moved, used) = run(&reviews, together, move_reviews, None).await;
        told(
            &format!("move reviews, full edit, together: {together}"),
            &used,
        );
        assert!(used.tokens < most);
        let (_, used) = run(&stars, together, "A zväčši názov produktu", Some(&moved)).await;
        told(
            &format!("follow-up, full edit, together: {together}"),
            &used,
        );
        assert!(used.tokens < most_next);
    }
    builder.abort();
}
