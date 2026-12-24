use commerce::catalog::products::ProductStatus;
use sqlx::PgPool;

use crate::product_csv::setup;

const OLD_HEADER: &str = "Handle,Title,Body (HTML),Vendor,Product Category,Type,Tags,Published,\
Option1 Name,Option1 Value,Option2 Name,Option2 Value,Option3 Name,Option3 Value,Variant SKU,\
Variant Grams,Variant Inventory Tracker,Variant Inventory Qty,Variant Inventory Policy,\
Variant Fulfillment Service,Variant Price,Variant Compare At Price,Variant Requires Shipping,\
Variant Taxable,Variant Barcode,Image Src,Image Position,Image Alt Text,Gift Card,Variant Image,\
Status";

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
        m.sku, "the-band-tee-m-cervena",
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
