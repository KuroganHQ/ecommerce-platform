use commerce::catalog::products::{Product, ProductStatus};
use commerce::portability::imports::DataImportStatus;
use platform::db::tenant_tx;
use sqlx::PgPool;

use crate::product_csv::{Ctx, codes, setup};
use crate::shopify_csv::Pictures;

const EXPORT: &str = include_str!("../../../../fixtures/woocommerce/products.csv");
const CZECH: &str = include_str!("../../../../fixtures/woocommerce/header-cs.csv");
const SLOVAK: &str = include_str!("../../../../fixtures/woocommerce/header-sk.csv");
const UPLOADS: &str = "https://obchod.example/wp-content/uploads/2026/03";

const NAMED: [(u64, &str); 10] = [
    (6, "any_value"),
    (7, "disabled_variant"),
    (8, "missing_parent"),
    (9, "unsupported_type"),
    (10, "unsupported_type"),
    (11, "unsupported_type"),
    (16, "shared_stock"),
    (18, "too_many_options"),
    (19, "no_variants"),
    (20, "invalid_gtin"),
];

fn export(web: &Pictures) -> String {
    EXPORT.replace(UPLOADS, &web.base)
}

fn rows(lines: &[usize]) -> String {
    let all: Vec<&str> = EXPORT.lines().collect();
    let picked = lines.iter().map(|n| all[n - 1]);
    let text: Vec<&str> = std::iter::once(all[0]).chain(picked).collect();
    text.join("\n") + "\n"
}

fn name(p: &Product) -> &str {
    &p.translations[0].name
}

async fn sku_like(c: &Ctx, pattern: &str) -> Vec<String> {
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query_scalar("SELECT sku FROM variants WHERE sku LIKE $1 ORDER BY sku")
        .bind(pattern)
        .fetch_all(&mut *tx)
        .await
        .unwrap()
}

async fn level(c: &Ctx, sku: &str) -> (i32, bool) {
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query_as(
        "SELECT coalesce(l.on_hand, 0), coalesce(l.track, true)
         FROM variants v LEFT JOIN inventory_levels l ON l.variant_id = v.id WHERE v.sku = $1",
    )
    .bind(sku)
    .fetch_one(&mut *tx)
    .await
    .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_woocommerce_file_brings_what_it_can_and_names_the_rest(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    let file = export(&web);
    let run = c.analyzed(&file).await;
    assert_eq!(run.error, None);
    assert_eq!(codes(&run), NAMED);
    let report = run.report.unwrap();
    assert_eq!((report.new, report.counts["new_products"]), (8, 6));
    assert_eq!(report.woocommerce.unwrap().currency, "CZK");
    assert_eq!(report.shopify, None);
    assert!(web.asked().is_empty(), "the check saves nothing");

    let run = c.import(&file).await;
    assert_eq!((run.progress.created, run.progress.updated), (8, 0));

    let mug = c.product_with("00123").await;
    assert_eq!(mug.status, ProductStatus::Draft);
    assert_eq!(name(&mug), "Hrnek \"Ráno\", modrý");
    assert_eq!(
        mug.translations[0].description_html,
        "<p>Ručně malovaný hrnek, objem <strong>0,3 l</strong>.<br>Do myčky.</p>\n\
         <ul>\n\t<li>porcelán</li>\n</ul>\n<p>Cesta C:\\novinky</p>"
    );
    assert_eq!(
        mug.category_ids.len(),
        2,
        "a comma in a name splits nothing"
    );
    let v = &mug.variants[0];
    assert_eq!(
        (v.ean.as_deref(), v.weight_g),
        (Some("4006381333931"), Some(350))
    );
    assert_eq!(
        c.price(c.shop.czk, v.id).await,
        Some(19_950),
        "not the sale"
    );
    assert_eq!(level(&c, "00123").await, (12, true));
    assert_eq!(mug.media.len(), 2);

    assert_eq!(
        sku_like(&c, "svicka%").await.len(),
        2,
        "same name, two products"
    );
    let tea = &sku_like(&c, "CAJ").await[0];
    assert_eq!(name(&c.product_with(tea).await), "-20 % čaj");
    assert_eq!(level(&c, tea).await, (0, false), "sold on back order");
}

#[sqlx::test(migrations = "../../migrations")]
async fn variants_take_the_rest_from_their_product(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    c.import(&export(&web)).await;

    let tee = c.product_with("TRICKO-M-S").await;
    assert_eq!(name(&tee), "Tričko Basic");
    assert_eq!(tee.translations[0].description_html, "<p>Měkké tričko</p>");
    assert_eq!(tee.category_ids.len(), 1);
    let options: Vec<&str> = tee
        .options
        .iter()
        .map(|o| o.name_i18n["cs"].as_str())
        .collect();
    assert_eq!(options, ["Barva", "Velikost"], "not the material");
    let colours: Vec<&str> = tee.options[0]
        .values
        .iter()
        .map(|v| v.name_i18n["cs"].as_str())
        .collect();
    assert_eq!(colours, ["Modrá", "Bílá, krémová"]);
    let [blue, white] = &tee.variants[..] else {
        panic!("two variants: {:?}", tee.variants)
    };
    assert_eq!((blue.weight_g, white.weight_g), (Some(180), Some(200)));
    assert!(white.sku.starts_with("tricko_"), "{}", white.sku);
    let owners: Vec<Option<&str>> = tee.media.iter().map(|m| m.variant_sku.as_deref()).collect();
    assert_eq!(
        owners,
        [None, None, Some("TRICKO-M-S"), Some(white.sku.as_str())]
    );
    assert_eq!(level(&c, &blue.sku).await, (5, true));
    assert_eq!(level(&c, &white.sku).await, (0, false), "not counted there");

    let hoodies = sku_like(&c, "mikina%").await;
    assert_eq!(hoodies.len(), 2, "the parent stands below its variants");
    for sku in &hoodies {
        assert_eq!(level(&c, sku).await, (0, true), "one shared stock");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_czech_or_slovak_admin_names_the_columns_its_way(db: PgPool) {
    let c = setup(db).await;
    let (_, body) = EXPORT.split_once('\n').unwrap();
    let english = c.analyzed(EXPORT).await.report.unwrap();
    for header in [CZECH, SLOVAK] {
        let run = c.analyzed(&format!("{header}{body}")).await;
        assert_eq!(run.error, None);
        let report = run.report.unwrap();
        assert_eq!(report.errors, english.errors);
        assert_eq!(report.changes, english.changes);
        assert_eq!(report.ignored.len(), english.ignored.len());
    }

    let german = "ID,Typ,Artikelnummer,Name\n1,simple,A-1,Tasse\n";
    let run = c.analyzed(german).await;
    assert_eq!(run.status, DataImportStatus::Failed);
    let error = run.error.unwrap();
    assert!(error.contains("WooCommerce"), "{error}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_merchant_chooses_the_market_of_the_prices(db: PgPool) {
    let c = setup(db).await;
    let file = rows(&[4, 3]).replace(UPLOADS, "ftp://no");
    let run = c.analyzed_for(c.shop.sk, &file).await;
    let market = run.report.as_ref().unwrap().woocommerce.clone().unwrap();
    assert_eq!(market.currency, "EUR");
    c.step(run.id, "apply").await;
    let tee = c.product_with("TRICKO-M-S").await;
    let id = tee.variants[0].id;
    assert_eq!(c.price(c.shop.eur, id).await, Some(34_900));
    assert_eq!(c.price(c.shop.czk, id).await, None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn another_shop_with_the_same_ids_changes_nothing_here(db: PgPool) {
    let c = setup(db).await;
    c.import(&rows(&[12])).await;
    let before = sku_like(&c, "svicka%").await;
    let run = c.import(&rows(&[12]).replace("Svíčka", "Lampa")).await;
    assert_eq!((run.progress.created, run.progress.updated), (1, 0));
    assert_eq!(sku_like(&c, "svicka%").await, before);
    assert_eq!(sku_like(&c, "lampa%").await.len(), 1);
}
