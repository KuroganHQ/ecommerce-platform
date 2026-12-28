use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use commerce::catalog::products::{self, Product, ProductStatus};
use commerce::portability::imports::{self, DataImportStatus};
use commerce::portability::product_file::CsvFormat;
use platform::db::tenant_tx;
use platform::http::SafeClient;
use sqlx::PgPool;
use tokio::sync::Notify;

use crate::product_csv::{codes, setup};

const OLD_HEADER: &str = "Handle,Title,Body (HTML),Vendor,Product Category,Type,Tags,Published,\
Option1 Name,Option1 Value,Option2 Name,Option2 Value,Option3 Name,Option3 Value,Variant SKU,\
Variant Grams,Variant Inventory Tracker,Variant Inventory Qty,Variant Inventory Policy,\
Variant Fulfillment Service,Variant Price,Variant Compare At Price,Variant Requires Shipping,\
Variant Taxable,Variant Barcode,Image Src,Image Position,Image Alt Text,Gift Card,Variant Image,\
Status";

const HEADER: &str = "Title,URL handle,Description,Vendor,Product category,Type,Tags,\
Published on online store,Status,SKU,Barcodes,Option1 name,Option1 value,Option1 Linked To,\
Option2 name,Option2 value,Option2 Linked To,Option3 name,Option3 value,Option3 Linked To,Price,\
Compare-at price,Cost per item,Charge tax,Inventory tracker,Inventory quantity,\
Continue selling when out of stock,Weight value (grams),Weight unit for display,\
Requires shipping,Fulfillment service,Product image URL,Image position,Image alt text,\
Variant image URL,Gift card,SEO title,SEO description";

pub(crate) struct Pictures {
    pub(crate) base: String,
    asked: Arc<Mutex<Vec<String>>>,
    hanging: Arc<Notify>,
}

impl Pictures {
    pub(crate) async fn serve() -> Self {
        let asked: Arc<Mutex<Vec<String>>> = Arc::default();
        let hanging = Arc::new(Notify::new());
        let (log, hangs) = (asked.clone(), hanging.clone());
        let mut photo = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(8, 8)
            .write_to(&mut photo, image::ImageFormat::Png)
            .unwrap();
        let answer = move |Path(name): Path<String>| async move {
            let again = log.lock().unwrap().contains(&name);
            log.lock().unwrap().push(name.clone());
            let answer: Response = match name.as_str() {
                "hangs-once.jpg" if !again => {
                    hangs.notify_one();
                    std::future::pending().await
                }
                "missing.jpg" => StatusCode::NOT_FOUND.into_response(),
                "large.jpg" => vec![0_u8; 20 * 1024 * 1024 + 1].into_response(),
                _ => photo.into_inner().into_response(),
            };
            answer
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        let app = Router::new().route("/{name}", get(answer));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base,
            asked,
            hanging,
        }
    }

    fn url(&self, name: &str) -> String {
        format!("{}/{name}", self.base)
    }

    pub(crate) fn asked(&self) -> Vec<String> {
        let mut asked = self.asked.lock().unwrap().clone();
        asked.sort();
        asked
    }
}

fn alts(p: &Product) -> Vec<&str> {
    let alt = |m: &commerce::catalog::products::ProductMedia| m.alt_i18n.get("cs").cloned();
    assert!(p.media.iter().all(|m| alt(m).is_some()));
    p.media.iter().map(|m| m.alt_i18n["cs"].as_str()).collect()
}

fn csv(header: &str, rows: &[&[(&str, &str)]]) -> String {
    let headers: Vec<&str> = header.split(',').collect();
    let mut w = csv::Writer::from_writer(Vec::new());
    w.write_record(&headers).unwrap();
    for row in rows {
        for (name, _) in *row {
            assert!(headers.contains(name), "no column {name}");
        }
        let cell = |h: &&str| row.iter().find(|(name, _)| name == h).map_or("", |c| c.1);
        w.write_record(headers.iter().map(cell)).unwrap();
    }
    String::from_utf8(w.into_inner().unwrap()).unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shopify_file_becomes_draft_products_once(db: PgPool) {
    let c = setup(db).await;
    let file = csv(
        OLD_HEADER,
        &[
            &[
                ("Handle", "the-band-tee"),
                ("Title", "Tričko The Band"),
                ("Body (HTML)", "<p>Měkká bavlna</p>"),
                ("Vendor", "Harmony"),
                ("Type", "Trička"),
                ("Option1 Name", "Velikost"),
                ("Option1 Value", "S"),
                ("Option2 Name", "Barva"),
                ("Option2 Value", "Červená"),
                ("Variant SKU", "BAND-S-RED"),
                ("Variant Grams", "150.0"),
                ("Variant Inventory Tracker", "shopify"),
                ("Variant Inventory Qty", "47"),
                ("Variant Price", "499.00"),
                ("Variant Compare At Price", "699.00"),
                ("Variant Barcode", "'4006381333931"),
                ("Status", "active"),
            ],
            &[
                ("Handle", "the-band-tee"),
                ("Option1 Value", "M"),
                ("Option2 Value", "Červená"),
                ("Variant Inventory Tracker", "shopify"),
                ("Variant Inventory Qty", "-3"),
                ("Variant Price", "519.00"),
            ],
        ],
    );

    let run = c.analyzed(&file).await;
    assert_eq!(run.error, None);
    let report = run.report.unwrap();
    assert_eq!((report.rows, report.new), (2, 2), "{:?}", report.errors);

    c.import(&file).await;
    let p = c.product_with("BAND-S-RED").await;
    assert_eq!(p.status, ProductStatus::Draft, "whatever the file says");
    assert_eq!(p.brand.as_deref(), Some("Harmony"));
    let text = &p.translations[0];
    assert_eq!(
        (text.name.as_str(), text.slug.as_str()),
        ("Tričko The Band", "the-band-tee")
    );
    assert_eq!(p.category_ids.len(), 1);
    assert_eq!(p.options.len(), 2, "names stand on the first row only");
    let [s, m] = &p.variants[..] else {
        panic!("two variants: {:?}", p.variants)
    };
    assert_eq!(
        (s.weight_g, s.ean.as_deref()),
        (Some(150), Some("4006381333931"))
    );
    assert_eq!(
        m.sku, "the-band-tee_m_cervena-1c891b12",
        "built from the handle and the values"
    );
    assert_eq!(c.price(c.shop.czk, m.id).await, Some(51_900));
    let compared = "SELECT count(*) FROM variant_prices WHERE compare_at_minor IS NOT NULL
                    AND variant_id IN (SELECT id FROM variants WHERE sku LIKE 'BAND%')";
    assert_eq!(c.count(compared).await, 0);
    let sold_out = "SELECT count(*) FROM inventory_levels l JOIN variants v ON v.id = l.variant_id
                    WHERE v.sku LIKE 'the-band%' AND l.on_hand <> 0";
    assert_eq!(c.count(sold_out).await, 0, "a negative stock is none");
}

#[sqlx::test(migrations = "../../migrations")]
async fn pictures_keep_order_and_texts_and_are_asked_for_once(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    let (front, back, red) = (
        web.url("front.jpg"),
        web.url("back.jpg"),
        web.url("red.jpg"),
    );
    let file = csv(
        OLD_HEADER,
        &[
            &[
                ("Handle", "mug"),
                ("Title", "Hrnek"),
                ("Option1 Name", "Barva"),
                ("Option1 Value", "Bílá"),
                ("Variant Price", "199"),
                ("Image Src", &back),
                ("Image Position", "2"),
                ("Image Alt Text", "Zezadu"),
            ],
            &[
                ("Handle", "mug"),
                ("Option1 Value", "Červená"),
                ("Variant Price", "199"),
                ("Variant Image", &red),
                ("Image Src", &front),
                ("Image Position", "1"),
                ("Image Alt Text", "Zepředu"),
            ],
            &[
                ("Handle", "mug"),
                ("Image Src", &red),
                ("Image Position", "3"),
                ("Image Alt Text", "Červený"),
            ],
        ],
    );
    let run = c.import(&file).await;
    assert_eq!(run.progress.outcomes["new_pictures"], 3);
    let p = c.product_with("mug_cervena-3fb20817").await;
    assert_eq!(
        p.variants.len(),
        2,
        "a row with only a picture is no variant"
    );
    assert_eq!(alts(&p), ["Zepředu", "Zezadu", "Červený"]);
    let owners: Vec<Option<&str>> = p.media.iter().map(|m| m.variant_sku.as_deref()).collect();
    assert_eq!(owners, [None, None, Some("mug_cervena-3fb20817")]);

    c.import(&file).await;
    assert_eq!(web.asked(), ["back.jpg", "front.jpg", "red.jpg"]);

    let more = file
        .replace("front.jpg", "side.jpg")
        .replace("Hrnek", "Hrneček");
    c.import(&more).await;
    let p = c.product_with("mug_cervena-3fb20817").await;
    assert_eq!(p.media.len(), 4, "the new one is added, none is removed");
    assert_eq!(
        web.asked(),
        ["back.jpg", "front.jpg", "red.jpg", "side.jpg"]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_broken_picture_is_listed_and_the_product_arrives(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    let picture = |name: &str| web.url(name);
    let names = ["missing.jpg", "large.jpg", "good.jpg"].map(picture);
    let file = csv(
        OLD_HEADER,
        &[
            &[
                ("Handle", "mug"),
                ("Title", "Hrnek"),
                ("Image Src", &names[0]),
            ],
            &[("Handle", "mug"), ("Image Src", &names[1])],
            &[("Handle", "mug"), ("Image Src", "ftp://example.com/x.jpg")],
            &[("Handle", "mug"), ("Image Src", &names[2])],
        ],
    );
    let run = c.analyzed(&file).await;
    assert_eq!(codes(&run), [(4, "invalid_image")]);
    assert_eq!(run.report.as_ref().unwrap().counts["new_pictures"], 3);
    let run = c.step(run.id, "apply").await;
    assert_eq!(run.status, DataImportStatus::Applied);
    assert_eq!(
        codes(&run),
        [
            (2, "image_failed"),
            (3, "image_failed"),
            (4, "invalid_image")
        ]
    );
    assert_eq!(run.progress.outcomes["new_pictures"], 1);
    assert_eq!(c.product_with("mug-a19ee257").await.media.len(), 1);

    let before = c.traces().await;
    let run = c.analyzed(&file).await;
    let run = c.step(run.id, "apply").await;
    assert_eq!(run.progress.done, 0);
    assert_eq!(
        c.traces().await,
        before,
        "nothing is written the second time"
    );
    assert_eq!(web.asked().iter().filter(|n| *n == "good.jpg").count(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_job_that_died_does_not_ask_for_its_pictures_again(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    let urls = ["a.jpg", "b.jpg", "hangs-once.jpg"].map(|n| web.url(n));
    let file = csv(
        OLD_HEADER,
        &[
            &[
                ("Handle", "mug"),
                ("Title", "Hrnek"),
                ("Image Src", &urls[0]),
            ],
            &[
                ("Handle", "cup"),
                ("Title", "Šálek"),
                ("Image Src", &urls[1]),
            ],
            &[("Handle", "cup"), ("Image Src", &urls[2])],
        ],
    );
    let run = c.analyzed(&file).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    imports::apply(&mut tx, "boss", run.id).await.unwrap();
    tx.commit().await.unwrap();
    tokio::select! {
        () = c.run_step(run.id, "apply") => panic!("the last picture hangs"),
        () = web.hanging.notified() => {}
    }
    c.run_step(run.id, "apply").await;
    assert_eq!(c.product_with("mug-a19ee257").await.media.len(), 1);
    assert_eq!(c.product_with("cup-c6171781").await.media.len(), 2);
    assert_eq!(
        web.asked(),
        ["a.jpg", "b.jpg", "hangs-once.jpg", "hangs-once.jpg"]
    );
    assert_eq!(c.analyzed(&file).await.report.unwrap().records, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn our_own_file_carries_picture_addresses(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    let (a, b) = (web.url("a.jpg"), web.url("b.jpg"));
    let file = format!("sku,title,images\nCUP-1,Šálek,{a} | {b}\nTEE-1,,{a}\n");
    c.import(&file).await;
    let cup = c.product_with("CUP-1").await;
    let tee = c.product_with("TEE-1").await;
    assert_eq!((cup.media.len(), tee.media.len()), (2, 1));
    assert_eq!(cup.media[0].asset_id, tee.media[0].asset_id);
    assert_eq!(web.asked(), ["a.jpg", "b.jpg"], "one address, one download");

    for m in &cup.media {
        commerce::media::process(&c.runtime, &c.storage, c.shop.tenant, m.asset_id)
            .await
            .unwrap();
    }
    let export = c.export(CsvFormat::Semicolon).await;
    let row = export.lines().find(|l| l.contains("CUP-1")).unwrap();
    assert_eq!(row.matches("/media/").count(), 2, "{row}");
    assert_eq!(c.analyzed(&export).await.report.unwrap().records, 0);
    assert_eq!(web.asked().len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_current_header_row_and_its_traps(db: PgPool) {
    let c = setup(db).await;
    let file = csv(
        HEADER,
        &[
            &[
                ("Title", "Parfém"),
                ("URL handle", "parfem"),
                ("Option1 name", "Title"),
                ("Option1 value", "Default Title"),
                ("Price", "74.99"),
                ("Barcodes", "INTERNAL-1; isbn:978-1-4028-9462-6"),
                ("Weight value (grams)", "0"),
                ("Inventory quantity", "5"),
                ("Tags", "vůně"),
            ],
            &[
                ("Title", "Tričko"),
                ("URL handle", "tricko"),
                ("Option1 name", "Velikost"),
                ("Option1 value", "S+"),
                ("Inventory tracker", "shopify"),
                ("Inventory quantity", "7"),
                ("Barcodes", "5784397766"),
            ],
            &[("URL handle", "tricko"), ("Option1 value", "S-")],
        ],
    );
    let report = c.import(&file).await.report.unwrap();
    assert_eq!(report.ignored, ["Tags"], "only columns with a value");
    let other = c.analyzed(&file.replace("parfem", "vune")).await;
    assert_eq!(other.report.unwrap().counts["untracked"], 1);
    let shopify = report.shopify.unwrap();
    assert_eq!(shopify.currency, "CZK");
    let perfume = c.product_with("parfem-0fe44e48").await;
    assert!(perfume.options.is_empty());
    assert_eq!(perfume.variants[0].ean.as_deref(), Some("9781402894626"));
    assert_eq!(perfume.variants[0].weight_g, None);
    let stocked = "SELECT coalesce(sum(l.on_hand), 0)::bigint FROM inventory_levels l
                   JOIN variants v ON v.id = l.variant_id WHERE v.sku LIKE ";
    assert_eq!(
        c.sum(&format!("{stocked} 'parfem-%'")).await,
        0,
        "not tracked"
    );
    let always = "SELECT count(*) FROM inventory_levels l JOIN variants v ON v.id = l.variant_id
                  WHERE v.sku LIKE 'parfem-%' AND NOT l.track";
    assert_eq!(
        c.count(always).await,
        1,
        "sold without counting, as at Shopify"
    );
    assert_eq!(c.sum(&format!("{stocked} 'tricko_s-%'")).await, 7);
    let skus = "SELECT count(DISTINCT sku) FROM variants WHERE sku LIKE 'tricko%'";
    assert_eq!(c.count(skus).await, 2, "S+ and S- stay apart");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_existing_product_keeps_its_status_and_its_stock_is_set(db: PgPool) {
    let c = setup(db).await;
    let rows: &[&[(&str, &str)]] = &[
        &[
            ("Handle", "tee"),
            ("Title", "Tričko z Shopify"),
            ("Variant SKU", "TEE-1"),
            ("Variant Price", "150"),
            ("Variant Inventory Tracker", "shopify"),
            ("Variant Inventory Qty", "4"),
            ("Status", "archived"),
        ],
        &[
            ("Handle", "other"),
            ("Title", "Jiné"),
            ("Variant SKU", "OTHER-1"),
        ],
    ];
    let before = c.product_with("TEE-1").await;
    let run = c.import(&csv(OLD_HEADER, rows)).await;
    assert_eq!(run.progress.updated, 1, "{:?}", codes(&run));
    let after = c.product_with("TEE-1").await;
    assert_eq!((after.id, after.status), (before.id, before.status));
    assert_eq!(after.translations[0].slug, before.translations[0].slug);
    let report = c.analyzed(&csv(OLD_HEADER, rows)).await.report.unwrap();
    assert_eq!(report.counts["stock_set"], 1);

    let mixed = csv(
        OLD_HEADER,
        &[
            &[
                ("Handle", "tee"),
                ("Title", "Tričko z Shopify"),
                ("Variant SKU", "TEE-1"),
            ],
            &[
                ("Handle", "tee"),
                ("Option1 Value", "L"),
                ("Variant SKU", "OTHER-1"),
            ],
        ],
    );
    assert_eq!(codes(&c.analyzed(&mixed).await), [(3, "sku_taken")]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn rows_with_mistakes_are_listed_and_skipped(db: PgPool) {
    let c = setup(db).await;
    let long = "x".repeat(301);
    let mut file = csv(
        OLD_HEADER,
        &[
            &[
                ("Handle", "ok"),
                ("Title", "V pořádku"),
                ("Variant SKU", "OK-1"),
            ],
            &[("Title", "Bez adresy")],
            &[("Handle", "no-title"), ("Variant SKU", "NT-1")],
            &[
                ("Handle", "gift"),
                ("Title", "Poukaz"),
                ("Gift Card", "true"),
            ],
            &[
                ("Handle", "again"),
                ("Title", "Znovu"),
                ("Variant SKU", "OK-1"),
            ],
            &[
                ("Handle", "space"),
                ("Title", "Mezera"),
                ("Variant SKU", "A B"),
            ],
            &[
                ("Handle", "price"),
                ("Title", "Cena"),
                ("Variant Price", "1,234.50"),
            ],
            &[
                ("Handle", "stock"),
                ("Title", "Sklad"),
                ("Variant Inventory Tracker", "shopify"),
                ("Variant Inventory Qty", "hodně"),
            ],
            &[
                ("Handle", "weight"),
                ("Title", "Váha"),
                ("Variant Grams", "1 kg"),
            ],
            &[("Handle", "long"), ("Title", &long)],
            &[
                ("Handle", "twins"),
                ("Title", "Dvojčata"),
                ("Option1 Name", "Velikost"),
                ("Option1 Value", "M"),
                ("Variant SKU", "TW-1"),
            ],
            &[
                ("Handle", "twins"),
                ("Option1 Value", "M"),
                ("Variant SKU", "TW-2"),
            ],
            &[
                ("Handle", "ok"),
                ("Title", "Jiný název"),
                ("Variant SKU", "OK-2"),
            ],
        ],
    );
    file.push_str(&format!("wide,Široký{}x\n", ",".repeat(40)));
    let run = c.import(&file).await;
    let expected = [
        (3, "missing"),
        (4, "missing"),
        (5, "gift_card"),
        (6, "duplicate_sku"),
        (7, "invalid_sku"),
        (8, "invalid_amount"),
        (9, "invalid_stock"),
        (10, "invalid_weight"),
        (11, "too_long"),
        (12, "invalid_variants"),
        (14, "conflicting_value"),
        (15, "malformed_row"),
    ];
    assert_eq!(codes(&run), expected);
    assert_eq!(run.progress.created, 1);
}

fn many_pictures(urls: &[String]) -> String {
    let rows: Vec<[(&str, &str); 3]> = urls
        .iter()
        .enumerate()
        .map(|(n, url)| {
            let title = if n == 0 { "Hrnek" } else { "" };
            [("Handle", "mug"), ("Title", title), ("Image Src", url)]
        })
        .collect();
    let rows: Vec<&[(&str, &str)]> = rows.iter().map(|r| &r[..]).collect();
    csv(OLD_HEADER, &rows)
}

#[sqlx::test(migrations = "../../migrations")]
async fn pictures_over_the_limit_are_listed(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    let urls: Vec<String> = (0..102).map(|n| web.url(&format!("{n}.jpg"))).collect();
    let run = c.import(&many_pictures(&urls)).await;
    let expected = [(102, "too_many_images"), (103, "too_many_images")];
    assert_eq!(codes(&run), expected);
    assert_eq!(c.product_with("mug-a19ee257").await.media.len(), 100);
    assert_eq!(web.asked().len(), 100);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_file_wins_over_later_changes_in_the_shop(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    let url = web.url("a.jpg");
    let row = [
        ("Handle", "mug"),
        ("Title", "Hrnek"),
        ("Variant Price", "199"),
        ("Image Src", url.as_str()),
    ];
    let file = csv(OLD_HEADER, &[&row]);
    c.import(&file).await;
    let mug = c.product_with("mug-a19ee257").await;

    let mut input = products::product_input(&mug);
    input.media.clear();
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    products::replace(&mut tx, "boss", mug.id, &input)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let dearer = "sku,price_cz\nmug-a19ee257,250\n";
    c.import(dearer).await;
    c.import(&file).await;
    let again = c.product_with("mug-a19ee257").await;
    assert_eq!(again.media[0].asset_id, mug.media[0].asset_id);
    assert_eq!(web.asked().len(), 1, "taken off the product: no download");
    let price = c.price(c.shop.czk, mug.variants[0].id).await;
    assert_eq!(price, Some(19_900));

    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    products::replace(&mut tx, "boss", mug.id, &input)
        .await
        .unwrap();
    commerce::media::delete(&mut tx, &c.storage, "boss", mug.media[0].asset_id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    c.import(&file).await;
    assert_eq!(web.asked().len(), 2, "gone from the shop: downloaded again");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_built_sku_never_meets_another_product(db: PgPool) {
    let c = setup(db).await;
    let products = [
        ("tee", "Red"),
        ("tee-red", ""),
        ("linen-shirt", "blue"),
        ("linen", "shirt-blue"),
        ("sign", "a_b"),
        ("sign-2", "a/b"),
        ("sign_2", "a/b"),
        ("sign 2", "a/b"),
        ("letter-c", ""),
        ("letter-č", ""),
    ];
    for (handle, option) in products {
        let title = format!("{handle} {option}");
        let row = [
            ("Handle", handle),
            ("Title", title.as_str()),
            ("Option1 Name", if option.is_empty() { "" } else { "Druh" }),
            ("Option1 Value", option),
        ];
        let run = c.import(&csv(OLD_HEADER, &[&row])).await;
        assert_eq!(run.progress.created, 1, "{title}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refused_row_brings_no_picture(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    let [a, b, both, only, wide] =
        ["a.jpg", "b.jpg", "both.jpg", "only.jpg", "wide.jpg"].map(|n| web.url(n));
    let own = format!("sku,title,price_cz,images\nCUP-1,Šálek,much,{a}\nCUP-2,Šálek,10,{b}\n");
    assert_eq!(codes(&c.import(&own).await), [(2, "invalid_amount")]);
    assert_eq!(web.asked(), ["b.jpg"]);

    let mut file = csv(
        OLD_HEADER,
        &[
            &[
                ("Handle", "mug"),
                ("Title", "Hrnek"),
                ("Option1 Name", "Barva"),
                ("Option1 Value", "Red"),
                ("Variant Price", "much"),
                ("Image Src", &a),
                ("Variant Image", &both),
            ],
            &[
                ("Handle", "mug"),
                ("Option1 Value", "Blue"),
                ("Variant Price", "10"),
                ("Variant Image", &both),
            ],
            &[("Handle", "mug"), ("Image Src", &only)],
            &[("Handle", "mug"), ("Image Src", &wide)],
        ],
    );
    file.truncate(file.trim_end().len());
    file.push_str(",,x\n");
    let run = c.import(&file).await;
    assert_eq!(codes(&run), [(2, "invalid_amount"), (5, "malformed_row")]);
    assert_eq!(web.asked(), ["b.jpg", "both.jpg", "only.jpg"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shopify_file_needs_a_place_for_its_prices(db: PgPool) {
    let c = setup(db).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let none = sqlx::query("UPDATE markets SET price_list_id = NULL WHERE is_default")
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(none.rows_affected(), 1);
    tx.commit().await.unwrap();
    let row = [
        ("Handle", "mug"),
        ("Title", "Hrnek"),
        ("Variant Price", "10"),
    ];
    let run = c.analyzed(&csv(OLD_HEADER, &[&row])).await;
    assert_eq!(run.status, DataImportStatus::Failed);
    assert!(run.error.unwrap().contains("has no price list"));
    assert!(run.report.is_none(), "no market is named");

    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query("UPDATE markets SET price_list_id = $1 WHERE is_default")
        .bind(c.shop.czk)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let again = c.step(run.id, "analyze").await;
    assert_eq!(again.status, DataImportStatus::Analyzed, "the same upload");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_picture_nobody_stored_is_not_counted(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    let mut urls: Vec<String> = (0..101).map(|n| web.url(&format!("{n}.jpg"))).collect();
    urls[5] = web.url("missing.jpg");
    let file = many_pictures(&urls);
    let run = c.analyzed(&file).await;
    let run = c.step(run.id, "apply").await;
    assert_eq!(run.progress.outcomes["new_pictures"], 99);
    assert_eq!(codes(&run), [(7, "image_failed"), (102, "too_many_images")]);
    let before = c.traces().await;
    let run = c.analyzed(&file).await;
    let run = c.step(run.id, "apply").await;
    assert_eq!(run.progress.done, 0);
    assert_eq!(c.traces().await, before);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refused_product_asks_for_no_picture_and_says_why_once(db: PgPool) {
    let c = setup(db).await;
    let web = Pictures::serve().await;
    let (a, b) = (web.url("a.jpg"), web.url("b.jpg"));
    let size = [("Handle", "tee"), ("Option1 Value", "M")];
    let first = [
        size[0],
        size[1],
        ("Title", "Tričko"),
        ("Option1 Name", "Velikost"),
        ("Variant SKU", "TEE-A"),
        ("Image Src", a.as_str()),
    ];
    let twin = [size[0], size[1], ("Variant SKU", "TEE-B")];
    let picture = [size[0], ("Image Src", b.as_str())];
    let file = csv(OLD_HEADER, &[&first, &twin, &picture]);
    let run = c.import(&file).await;
    assert_eq!(codes(&run), [(2, "invalid_variants")]);
    assert_eq!(run.report.unwrap().invalid_rows, 2);
    assert!(web.asked().is_empty());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_built_sku_never_meets_one_a_person_chose(db: PgPool) {
    let c = setup(db).await;
    c.import("sku,title,status,price_cz\nlinen-shirt,Lněná košile,active,900\n")
        .await;
    let before = c.product_with("linen-shirt").await;
    let row = [
        ("Handle", "linen-shirt"),
        ("Title", "Linen shirt"),
        ("Variant Price", "10"),
    ];
    let file = csv(OLD_HEADER, &[&row]);
    let run = c.import(&file).await;
    assert_eq!((run.progress.created, run.progress.updated), (1, 0));
    let after = c.product_with("linen-shirt").await;
    assert_eq!(after.translations[0].name, "Lněná košile");
    assert_eq!(after.status, ProductStatus::Active);
    let price = c.price(c.shop.czk, before.variants[0].id).await;
    assert_eq!(price, Some(90_000));
    let new = c.product_with("linen-shirt-f15af48d").await;
    assert_eq!(new.status, ProductStatus::Draft);
    assert_eq!(c.import(&file).await.progress.done, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_picture_that_cannot_be_fetched_has_one_text(db: PgPool) {
    let mut c = setup(db).await;
    c.fetch = SafeClient::new(Vec::<String>::new()).unwrap();
    let web = Pictures::serve().await;
    let inside = web.url("a.jpg");
    let file = csv(
        OLD_HEADER,
        &[
            &[("Handle", "a"), ("Title", "A"), ("Image Src", &inside)],
            &[
                ("Handle", "b"),
                ("Title", "B"),
                ("Image Src", "http://no-such-name.invalid/a.jpg"),
            ],
        ],
    );
    let run = c.analyzed(&file).await;
    let run = c.step(run.id, "apply").await;
    let errors = run.report.unwrap().errors;
    let texts: Vec<&str> = errors
        .iter()
        .map(|e| e.detail.split_once(".jpg: ").unwrap().1)
        .collect();
    assert_eq!(texts.len(), 2);
    assert_eq!(texts[0], texts[1]);
    assert!(web.asked().is_empty());
}
