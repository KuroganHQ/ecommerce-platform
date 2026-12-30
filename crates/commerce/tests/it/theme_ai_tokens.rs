use std::path::Path;
use std::sync::Arc;

use chrono::{DateTime, Utc};
use commerce::ai::Ai;
use commerce::themes::ai_edit::RunDetail;
use commerce::themes::archive::Source;
use platform::db::tenant_tx;
use platform::storage::Storage;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::theme_ai::{end_turn, request, scripted, setup_with, spawn_builder, step, tool_turn};

const PRODUCT: &str = "src/pages/p/[slug].astro";
const REVIEWS: &str = "src/components/Reviews.astro";

pub fn shipped_theme() -> Source {
    fn add(source: &mut Source, root: &Path, dir: &Path) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let name = path.strip_prefix(root).unwrap().to_str().unwrap();
            if FILES_ADDED_AFTER_BEFORE.contains(&name) {
                continue;
            }
            if [
                "node_modules",
                "dist",
                ".astro",
                ".wrangler",
                "test",
                "vitest.config.ts",
                "wrangler.json",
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

type Calls = Vec<(i64, i64)>;

const COLOUR: &str = "a full edit of the buy colour";
const HEADLINE: &str = "a full edit of the headline";
const REVIEWS_UP: &str = "reviews above the description";
const FOLLOW_UP: &str = "a larger product name after it";

const FILES_ADDED_AFTER_BEFORE: [&str; 5] = [
    "src/custom-sections.d.ts",
    "src/lib/page-sections.ts",
    "src/sections/component.astro",
    "src/sections/custom",
    "src/sections/page_text.astro",
];

const BEFORE: [(&str, &[(i64, i64)]); 4] = [
    (
        COLOUR,
        &[(6861, 22), (7191, 177), (7465, 16), (7526, 16), (13637, 34)],
    ),
    (HEADLINE, &[(6861, 72), (7730, 42)]),
    (
        REVIEWS_UP,
        &[
            (6859, 74),
            (10735, 190),
            (10996, 16),
            (11058, 16),
            (17169, 45),
        ],
    ),
    (
        FOLLOW_UP,
        &[
            (7025, 93),
            (14069, 145),
            (14285, 16),
            (14347, 16),
            (20458, 27),
        ],
    ),
];

fn tools_before() -> bool {
    std::env::var("THEME_TOOLS").is_ok_and(|tools| tools == "before")
}

#[derive(Clone)]
struct Script {
    reads: &'static [&'static str],
    edits: Vec<(&'static str, Value)>,
    page: &'static str,
    also_shows_on: &'static [&'static str],
    says: &'static str,
}

fn agent(script: &Script, together: bool) -> Ai {
    let Script {
        reads,
        edits,
        page,
        also_shows_on,
        says,
    } = script.clone();
    let check = if tools_before() {
        ("run_checks", json!({}))
    } else {
        ("run_checks", json!({ "page": page }))
    };
    let read: Vec<_> = reads
        .iter()
        .map(|path| ("read_file", json!({ "path": path })))
        .collect();
    let mut turns = vec![read];
    if !edits.is_empty() {
        turns.push(edits);
        if together {
            turns[1].push(check);
        } else {
            turns.push(vec![("quick_check", json!({}))]);
            turns.push(vec![check]);
        }
        if !tools_before() && !also_shows_on.is_empty() {
            turns.push(vec![("see_pages", json!({ "pages": also_shows_on }))]);
        }
    }
    scripted(move |messages| {
        let said = messages.iter().filter(|m| m["role"] == "assistant").count();
        turns
            .get(said)
            .map_or_else(|| end_turn(says), |calls| tool_turn(calls))
    })
}

pub async fn calls(runtime: &PgPool, tenant: Uuid, feature: &str, since: DateTime<Utc>) -> Calls {
    let mut tx = tenant_tx(runtime, tenant).await.unwrap();
    sqlx::query_as(
        "SELECT input_tokens, output_tokens FROM ai_usage WHERE feature = $1 AND at >= $2
         ORDER BY at",
    )
    .bind(feature)
    .bind(since)
    .fetch_all(&mut *tx)
    .await
    .unwrap()
}

pub struct Price {
    pub read: f64,
    pub write: f64,
    pub output: f64,
}

const OPUS: Price = Price {
    read: 0.2,
    write: 5.0,
    output: 20.0,
};

pub fn tokens(calls: &[(i64, i64)]) -> i64 {
    calls.iter().map(|(input, said)| input + said).sum()
}

pub fn told(what: &str, calls: &[(i64, i64)], price: &Price) {
    let mut usd = 0.0;
    let mut cached = 0;
    for (input, said) in calls {
        usd += cached as f64 * price.read
            + (input - cached) as f64 * price.write
            + *said as f64 * price.output;
        cached = *input;
    }
    println!(
        "{what}: {} calls, {} tokens, ${:.4}",
        calls.len(),
        tokens(calls),
        usd / 1e6
    );
}

pub async fn shipped_shop(db: &PgPool) -> (PgPool, Storage, Shop) {
    let theme = shipped_theme();
    let (runtime, storage, shop) = setup_with(db, &theme).await;
    let sections = [
        "hero",
        "categories",
        "products",
        "for_you",
        "blog",
        "text_picture",
    ];
    sqlx::query("UPDATE platform.theme_artifacts SET tokens = $1, sections = $2")
        .bind(serde_json::from_slice::<Value>(&theme.files["theme.tokens.json"]).unwrap())
        .bind(sections.map(String::from))
        .execute(&runtime)
        .await
        .unwrap();
    (runtime, storage, shop)
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_same_work_costs_fewer_tokens_than_before(db: PgPool) {
    let (runtime, storage, shop) = shipped_shop(&db).await;
    let builder = spawn_builder(
        runtime.clone(),
        storage.clone(),
        shop.tenant,
        Arc::new(|_, _| true),
    );
    let run = async |script: &Script, together: bool, prompt: &str, on: Option<&RunDetail>| {
        let since = Utc::now();
        let ai = agent(script, together);
        let done = step(&runtime, &storage, &ai, shop.tenant, &request(prompt, on)).await;
        let expected = if script.edits.is_empty() {
            "unchanged"
        } else {
            "succeeded"
        };
        assert_eq!(done.run.status, expected, "{:?}", done.run.error);
        for step in &done.steps {
            assert!(step.ok || step.tool == "quick_check", "{step:?}");
        }
        let calls = calls(&runtime, shop.tenant, "theme_edit", since).await;
        assert_eq!(tokens(&calls), done.run.tokens);
        (done, calls)
    };

    let colour = Script {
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
        also_shows_on: &["home", "category"],
        says: "The buy button is now dark green on every page and in the checkout. Pointing at it makes it a shade darker.",
    };
    let headline = Script {
        reads: &[
            "src/pages/index.astro",
            "src/sections/hero.astro",
            "src/variants/home/panels/hero.astro",
        ],
        edits: vec![],
        page: "home",
        also_shows_on: &[],
        says: "The headline of the home page is the shop's own text, so I changed nothing in the theme. You can change it under Online store > Home page.",
    };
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
        also_shows_on: &[],
        says: "Reviews now stand right under the buy button, above the description, on a phone and on a computer. Everything else on the product page stayed as it was.",
    };
    let name = Script {
        reads: &[
            PRODUCT,
            REVIEWS,
            "src/styles/global.css",
            "checks/ai-edit.spec.ts",
        ],
        edits: vec![
            replace(
                PRODUCT,
                "class=\"text-3xl normal-case md:text-[2.5rem]\"",
                "class=\"text-4xl md:text-[3rem]\"",
            ),
            check_file(
                "reviews stand above the description and the name is larger",
                "/p/x",
                "await expect(page.getByRole(\"heading\", { level: 1 })).toHaveCSS(\"font-size\", \"36px\");",
            ),
        ],
        page: "product",
        also_shows_on: &[],
        says: "The name of the product is larger, and the reviews stay above the description.",
    };

    let ways: &[bool] = if tools_before() {
        &[false]
    } else {
        &[false, true]
    };
    for together in ways.iter().copied() {
        let (_, of_colour) = run(
            &colour,
            together,
            "Zmeň farbu tlačidla Kúpiť na zelenú",
            None,
        )
        .await;
        let wish = "Zmeň nadpis na „Jarná kolekcia je tu“";
        let (_, of_headline) = run(&headline, together, wish, None).await;
        let wish = "Presuň recenzie nad popis produktu";
        let (moved, of_reviews) = run(&reviews, together, wish, None).await;
        let wish = "A zväčši názov produktu";
        let (_, of_name) = run(&name, together, wish, Some(&moved)).await;
        for ((what, before), now) in
            BEFORE
                .iter()
                .zip([of_colour, of_headline, of_reviews, of_name])
        {
            if tools_before() {
                println!("    ({what:?}, &{now:?}),");
                continue;
            }
            told(&format!("{what}, before"), before, &OPUS);
            told(&format!("{what}, now, together: {together}"), &now, &OPUS);
            assert!(tokens(&now) < tokens(before), "{what}");
        }
    }
    builder.abort();
}
