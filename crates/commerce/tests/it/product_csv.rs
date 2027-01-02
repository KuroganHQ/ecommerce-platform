use commerce::catalog::products::{self, Product, ProductStatus};
use commerce::inventory::{self, MovementRef};
use commerce::portability::imports::{
    self, AnalyzeInput, DataImport, DataImportKind, DataImportStatus, Mapping, NewDataImport,
};
use commerce::portability::product_file::CsvFormat;
use commerce::portability::products::export;
use commerce::pricing;
use object_store::path::Path;
use object_store::{ObjectStoreExt, PutPayload};
use platform::db::tenant_tx;
use platform::http::SafeClient;
use platform::storage::Storage;
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

pub(crate) struct Ctx {
    pub(crate) owner: PgPool,
    pub(crate) runtime: PgPool,
    pub(crate) storage: Storage,
    pub(crate) shop: Shop,
    pub(crate) fetch: SafeClient,
}

struct Sheet {
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
}

impl Sheet {
    fn column(&self, header: &str) -> usize {
        self.headers
            .iter()
            .position(|h| h.starts_with(header))
            .unwrap_or_else(|| panic!("no column {header} in {:?}", self.headers))
    }

    fn cell(&mut self, sku: &str, header: &str) -> &mut String {
        let (s, c) = (self.column("sku"), self.column(header));
        let row = self.rows.iter_mut().find(|r| r[s] == sku).unwrap();
        &mut row[c]
    }

    fn set(&mut self, sku: &str, header: &str, value: &str) {
        *self.cell(sku, header) = value.into();
    }

    fn drop_column(&mut self, header: &str) {
        let c = self.column(header);
        self.headers.remove(c);
        for r in &mut self.rows {
            r.remove(c);
        }
    }

    fn csv(&self) -> String {
        let mut w = csv::Writer::from_writer(Vec::new());
        w.write_record(&self.headers).unwrap();
        for r in &self.rows {
            w.write_record(r).unwrap();
        }
        String::from_utf8(w.into_inner().unwrap()).unwrap()
    }
}

pub(crate) async fn setup(db: PgPool) -> Ctx {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "shop").await;
    Ctx {
        owner: db,
        runtime,
        storage: testkit::memory_storage(),
        shop,
        fetch: SafeClient::new(["localhost".to_owned()]).unwrap(),
    }
}

impl Ctx {
    pub(crate) async fn export(&self, format: CsvFormat) -> String {
        let bytes = export(
            &self.runtime,
            &self.storage,
            self.shop.tenant,
            "boss",
            format,
        )
        .await
        .unwrap();
        String::from_utf8(bytes).unwrap()
    }

    async fn sheet(&self) -> Sheet {
        let text = self.export(CsvFormat::Comma).await;
        let mut r = csv::Reader::from_reader(text.trim_start_matches('\u{feff}').as_bytes());
        let cells = |r: &csv::StringRecord| r.iter().map(str::to_owned).collect::<Vec<_>>();
        Sheet {
            headers: cells(r.headers().unwrap()),
            rows: r.records().map(|r| cells(&r.unwrap())).collect(),
        }
    }

    pub(crate) async fn run_step(&self, id: Uuid, step: &str) {
        let (db, tenant) = (&self.runtime, self.shop.tenant);
        imports::run_step(db, &self.storage, &self.fetch, tenant, id, step)
            .await
            .unwrap();
    }

    pub(crate) async fn step(&self, id: Uuid, step: &str) -> DataImport {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        match step {
            "analyze" => imports::analyze(&mut tx, "boss", id, &AnalyzeInput::default())
                .await
                .unwrap(),
            _ => imports::apply(&mut tx, "boss", id).await.unwrap(),
        };
        tx.commit().await.unwrap();
        self.run_step(id, step).await;
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        imports::get(&mut tx, id).await.unwrap()
    }

    pub(crate) async fn analyzed(&self, csv: &str) -> DataImport {
        self.analyzed_for(self.shop.cz, csv).await
    }

    pub(crate) async fn analyzed_for(&self, market_id: Uuid, csv: &str) -> DataImport {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        let input = NewDataImport {
            kind: DataImportKind::Products,
            market_id,
            upload_size: csv.len() as u64,
            mapping: Mapping::new(),
        };
        let id = imports::create(&mut tx, &self.storage, "boss", &input)
            .await
            .unwrap()
            .import
            .id;
        tx.commit().await.unwrap();
        let key = Path::from(format!("data-import-uploads/{}/{id}.csv", self.shop.tenant));
        self.storage
            .private
            .put(&key, PutPayload::from(csv.to_owned().into_bytes()))
            .await
            .unwrap();
        self.step(id, "analyze").await
    }

    pub(crate) async fn import(&self, csv: &str) -> DataImport {
        let run = self.analyzed(csv).await;
        assert_eq!(run.status, DataImportStatus::Analyzed, "{:?}", run.error);
        let run = self.step(run.id, "apply").await;
        assert_eq!(run.status, DataImportStatus::Applied, "{:?}", run.error);
        let again = self.analyzed(csv).await.report.unwrap();
        assert_eq!(again.records, 0, "the same file again: {:?}", again.changes);
        run
    }

    pub(crate) async fn traces(&self) -> [i64; 4] {
        let events = sqlx::query_scalar("SELECT count(*) FROM queue.outbox")
            .fetch_one(&self.owner)
            .await
            .unwrap();
        let mut out = [events, 0, 0, 0];
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        for (n, sql) in [
            "SELECT count(*) FROM audit_log WHERE action NOT LIKE 'data%'",
            "SELECT count(*) FROM price_intervals",
            "SELECT count(*) FROM stock_movements",
        ]
        .into_iter()
        .enumerate()
        {
            out[n + 1] = sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap();
        }
        assert!(
            out.iter().all(|n| *n > 0),
            "the counts see the shop: {out:?}"
        );
        out
    }

    pub(crate) async fn count(&self, sql: &'static str) -> i64 {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
    }

    pub(crate) async fn sum(&self, sql: &str) -> i64 {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        let sql = sqlx::AssertSqlSafe(sql.to_owned());
        sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
    }

    async fn stock(&self) -> i32 {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        inventory::get(&mut tx, self.shop.variants[0])
            .await
            .unwrap()
            .on_hand
    }

    async fn sell_one(&self, order: &str) {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        let r = MovementRef {
            ref_type: "order",
            ref_id: order,
        };
        let variant = self.shop.variants[0];
        inventory::reserve(&mut tx, &r, variant, 1).await.unwrap();
        inventory::commit(&mut tx, &r, variant, 1).await.unwrap();
        tx.commit().await.unwrap();
    }

    pub(crate) async fn product_with(&self, sku: &str) -> Product {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        let id: Uuid = sqlx::query_scalar("SELECT product_id FROM variants WHERE sku = $1")
            .bind(sku)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        products::get(&mut tx, id).await.unwrap()
    }

    pub(crate) async fn price(&self, list: Uuid, variant: Uuid) -> Option<i64> {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        pricing::list_prices(&mut tx, list, None, 1000)
            .await
            .unwrap()
            .items
            .iter()
            .find(|p| p.variant_id == variant)
            .map(|p| p.amount_minor)
    }
}

pub(crate) fn codes(run: &DataImport) -> Vec<(u64, &str)> {
    let report = run.report.as_ref().unwrap();
    report
        .errors
        .iter()
        .map(|e| (e.line, e.code.as_str()))
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_untouched_export_changes_nothing(db: PgPool) {
    let c = setup(db).await;
    let mut odd = testkit::catalog::product_input("0012", 3);
    odd.brand = Some("=Čapek & syn".into());
    odd.translations[0].name = "Tričko; \"modré\", dlouhé".into();
    odd.translations[0].description_html = "<p>První řádek</p>\r\n<p>Druhý, řádek</p>".into();
    odd.options[0].values[0]
        .name_i18n
        .insert("cs".into(), "10-12".into());
    odd.variants[0].ean = Some("4006381333931".into());
    testkit::catalog::create(&c.runtime, c.shop.tenant, &odd).await;
    let before = c.traces().await;
    for format in [CsvFormat::Semicolon, CsvFormat::Comma] {
        let text = c.export(format).await;
        assert!(text.starts_with('\u{feff}'), "Excel reads it as UTF-8");
        for kept in ["'=Čapek & syn", "'4006381333931", "'10-12", "'0012-1"] {
            assert!(text.contains(kept), "{kept} in {text}");
        }
        let r = c.analyzed(&text).await.report.unwrap();
        assert_eq!((r.rows, r.records, r.invalid_rows), (5, 0, 0), "{r:?}");
        assert_eq!(r.counts["unchanged"], 5);
        c.import(&text).await;
    }
    assert_eq!(
        c.traces().await,
        before,
        "no event, audit, history or movement"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn stock_moves_by_the_difference_and_only_once(db: PgPool) {
    let c = setup(db).await;
    let mut s = c.sheet().await;
    s.set("TEE-1", "stock", "15");
    c.sell_one("a").await;
    let run = c.analyzed(&s.csv()).await;
    let change = &run.report.as_ref().unwrap().changes[0];
    let field = &change.fields[0];
    assert_eq!(
        (
            change.sku.as_str(),
            field.field.as_str(),
            field.old.as_str(),
            field.new.as_str()
        ),
        ("TEE-1", "stock", "9", "14")
    );
    assert_eq!(c.stock().await, 9, "the dry run writes nothing");
    c.step(run.id, "apply").await;
    assert_eq!(c.stock().await, 14);

    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query("UPDATE data_imports SET status = 'applying' WHERE id = $1")
        .bind(run.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    c.run_step(run.id, "apply").await;
    assert_eq!(c.stock().await, 14, "a retried job does not move it again");
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let retried = imports::get(&mut tx, run.id).await.unwrap();
    assert_eq!(
        (retried.status, retried.progress.updated),
        (DataImportStatus::Applied, 1)
    );
    drop(tx);

    c.sell_one("b").await;
    let again = c.import(&s.csv()).await;
    assert_eq!(again.report.unwrap().records, 0);
    assert_eq!(c.stock().await, 13, "the same file again");

    s.set("TEE-1", "stock", "18");
    c.import(&s.csv()).await;
    assert_eq!(c.stock().await, 16, "eight more than exported, two sold");

    s.drop_column("stock_exported");
    let run = c.analyzed(&s.csv()).await;
    let r = run.report.unwrap();
    assert_eq!(
        (r.counts["stock_changes"], r.counts["stock_set"]),
        (1, 2),
        "also the row that has today's number: a sale until the import would be undone"
    );
    c.import(&s.csv()).await;
    assert_eq!(
        c.stock().await,
        18,
        "without the second column the number is set"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_price_change_reaches_history_and_events_like_an_edit_in_the_admin(db: PgPool) {
    let c = setup(db).await;
    let mut s = c.sheet().await;
    let before = c.traces().await;
    s.set("TEE-1", "price_cz", "1 139,50");
    c.import(&s.csv()).await;
    let after = c.traces().await;
    assert_eq!(c.price(c.shop.czk, c.shop.variants[0]).await, Some(113_950));
    assert_eq!(c.price(c.shop.eur, c.shop.variants[0]).await, Some(520));
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let history = pricing::price_history(
        &mut tx,
        c.shop.product,
        Some(c.shop.czk),
        chrono::Utc::now(),
    )
    .await
    .unwrap();
    let amounts: Vec<(i64, bool)> = history[0]
        .intervals
        .iter()
        .map(|i| (i.amount_minor, i.imported))
        .collect();
    assert_eq!(amounts, [(12_900, false), (113_950, false)]);
    assert_eq!(
        [
            after[0] - before[0],
            after[1] - before[1],
            after[2] - before[2]
        ],
        [1, 1, 1],
        "price.changed, one audit entry, one interval"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn mistakes_are_listed_and_the_rest_is_imported(db: PgPool) {
    let c = setup(db).await;
    let other = testkit::storefront::shop(&c.runtime, "other").await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let item = pricing::PriceItem {
        variant_id: c.shop.variants[1],
        amount_minor: 14_900,
        compare_at_minor: Some(Some(19_900)),
    };
    let input = pricing::PriceUpsert {
        reason: Default::default(),
        imported: false,
        items: vec![item],
    };
    pricing::upsert_prices(&mut tx, "boss", c.shop.czk, &input)
        .await
        .unwrap();
    let r = MovementRef {
        ref_type: "order",
        ref_id: "open",
    };
    inventory::reserve(&mut tx, &r, c.shop.variants[1], 4)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let (p, v) = (c.shop.product, c.shop.variants);
    let csv = format!(
        "product_id,variant_id,title,status,sku,gtin,weight_g,price_cz,price_xx,stock\n\
         {p},{},,,TEE-1,,,150,1,\n\
         {p},{},,,TEE-2,,,199,,\n\
         ,,,,TEE-2,,,,,5\n\
         ,{},,,,,,1,,\n\
         ,{},,,,,,1,,\n\
         {},,Cizí,,NEW-1,,,1,,\n\
         ,,,,NEW-2,,,1,,\n\
         ,,Hrnek,,,,,1,,\n\
         ,,Hrnek,,má mezeru,,,1,,\n\
         ,,Hrnek,,NEW-3,4006381333932,,1,,\n\
         ,,Hrnek,,NEW-4,,lehký,1,,\n\
         ,,Hrnek,,NEW-5,,,1.234,,\n\
         ,,Hrnek,,NEW-6,,,1,,-2\n\
         ,,Hrnek,prodej,NEW-7,,,1,,\n\
         ,,Hrnek,,NEW-8,,,1,,1,,,přebývá\n\
         ,,Talíř,,OK-1,,,99,,3\n",
        v[0],
        v[1],
        other.variants[0],
        Uuid::now_v7(),
        other.product,
    );
    let run = c.import(&csv).await;
    let want = [
        (17, "malformed_row"),
        (5, "duplicate_sku"),
        (6, "unknown_variant"),
        (7, "unknown_variant"),
        (8, "unknown_product"),
        (9, "missing"),
        (10, "missing"),
        (4, "price_above_compare_at"),
        (11, "invalid_sku"),
        (12, "invalid_gtin"),
        (13, "invalid_weight"),
        (14, "invalid_amount"),
        (15, "negative_stock"),
        (16, "invalid_status"),
    ];
    let sorted = |mut v: Vec<(u64, &'static str)>| {
        v.sort_unstable();
        v
    };
    let got = codes(&run);
    let want: Vec<_> = sorted(want.map(|(l, c)| (l - 1, c)).to_vec());
    assert_eq!(got, want);
    let r = run.report.as_ref().unwrap();
    assert_eq!((r.records, r.new, r.invalid_rows), (2, 1, 14));
    assert_eq!(r.ignored, ["price_xx"]);
    let detail = |line: u64| &r.errors.iter().find(|e| e.line == line).unwrap().detail;
    assert_eq!(detail(5), detail(6), "no hint that another shop has it");

    assert_eq!(c.price(c.shop.czk, v[0]).await, Some(15_000));
    assert_eq!(c.price(c.shop.czk, v[1]).await, Some(14_900));
    let made = c.product_with("OK-1").await;
    assert_eq!(made.status, ProductStatus::Draft);

    let run = c.import("sku,stock\nTEE-2,3\n").await;
    assert_eq!(codes(&run), [(2, "below_reserved")]);
}

const SPREADSHEET: &str = "\
title\tbrand\tdescription\tcategories\toption1_name\toption1_value\tsku\tprice_cz\tprice_sk\tstock\tstatus
Hrnek modrý\tKeramika\t<p>Dobrý</p><script>x()</script>\tKuchyň > Hrnky | trika\tVelikost\tMalý\tH-1\t199\t7,90\t4\tactive
Hrnek modrý\t\t\t\tVelikost\tVelký\tH-2\t249\t9,90\t6\t
Talíř\t\t\tkuchyň\t\t\tT-1\t99\t\t\t
";

#[sqlx::test(migrations = "../../migrations")]
async fn a_plain_spreadsheet_creates_products_once(db: PgPool) {
    let c = setup(db).await;
    let r = c.analyzed(SPREADSHEET).await.report.unwrap();
    assert_eq!(
        (r.records, r.new, r.counts["new_products"]),
        (3, 3, 2),
        "{r:?}"
    );
    let made: Vec<_> = r
        .new_products
        .iter()
        .map(|n| (n.line, n.sku.as_str(), n.title.as_str()))
        .collect();
    assert_eq!(made, [(2, "H-1", "Hrnek modrý"), (4, "T-1", "Talíř")]);
    let run = c.import(SPREADSHEET).await;
    assert_eq!((run.progress.created, run.progress.done), (3, 3));
    assert_eq!(run.progress.outcomes["new_products"], 2);
    let cup = c.product_with("H-1").await;
    assert_eq!((cup.status, cup.variants.len()), (ProductStatus::Active, 2));
    let t = &cup.translations[0];
    assert_eq!((t.locale.as_str(), t.slug.as_str()), ("cs", "hrnek-modry"));
    assert_eq!(t.description_html, "<p>Dobrý</p>");
    assert_eq!(cup.options[0].name_i18n["cs"], "Velikost");
    assert!(
        cup.category_ids.contains(&c.shop.category),
        "found by its name"
    );
    assert_eq!(cup.category_ids.len(), 2);
    let plate = c.product_with("T-1").await;
    assert_eq!(plate.status, ProductStatus::Draft);
    assert_eq!(plate.category_ids.len(), 1);
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let categories: i64 = sqlx::query_scalar("SELECT count(*) FROM categories")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(categories, 3, "Kuchyň and Hrnky are new, once");
    let history = pricing::price_history(&mut tx, cup.id, Some(c.shop.czk), chrono::Utc::now())
        .await
        .unwrap();
    assert!(
        history[0].intervals[0].imported,
        "no reduction claim for 30 days"
    );
    drop(tx);

    let before = c.traces().await;
    let again = c.import(SPREADSHEET).await.report.unwrap();
    assert_eq!((again.records, again.invalid_rows), (0, 0), "{again:?}");
    assert_eq!(c.traces().await, before);

    let mut s = c.sheet().await;
    s.set("H-1", "title", "Hrnek zelený");
    let mut row = s
        .rows
        .iter()
        .find(|r| r.contains(&"H-2".to_owned()))
        .unwrap()
        .clone();
    for (header, value) in [
        ("variant_id", ""),
        ("sku", "H-3"),
        ("option1_value", "Obří"),
        ("stock", "20"),
    ] {
        let at = s.column(header);
        row[at] = value.into();
    }
    s.rows.push(row);
    let run = c.import(&s.csv()).await;
    assert_eq!(codes(&run), []);
    let cup = c.product_with("H-3").await;
    assert_eq!(cup.variants.len(), 3);
    let names: Vec<_> = cup.translations.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["Hrnek zelený"]);
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let level = inventory::get(&mut tx, cup.variants[2].id).await.unwrap();
    assert_eq!(level.on_hand, 20, "a copied row brings its own stock");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_category_of_another_language_is_not_taken_for_the_one_in_the_file(db: PgPool) {
    let c = setup(db).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query(
        "INSERT INTO category_translations (tenant_id, category_id, locale, name, slug)
         VALUES ($1, $2, 'en', 'T-shirts', 't-shirts')",
    )
    .bind(c.shop.tenant)
    .bind(c.shop.category)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let csv = "sku,categories\nTEE-1,T-shirts > Trika\n";
    c.import(csv).await;
    let again = c.import(csv).await.report.unwrap();
    assert_eq!((again.records, again.invalid_rows), (0, 0), "{again:?}");
    let product = c.product_with("TEE-1").await;
    assert_eq!(product.category_ids.len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn markets_with_one_price_list_share_a_column(db: PgPool) {
    let c = setup(db).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query(
        "INSERT INTO markets (tenant_id, code, name, country_codes, currency, default_locale,
                              locales, tax_mode, is_default, price_list_id)
         SELECT tenant_id, 'b2b', 'B2B', country_codes, currency, default_locale, locales,
                tax_mode, false, price_list_id FROM markets WHERE id = $1",
    )
    .bind(c.shop.cz)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut s = c.sheet().await;
    s.set("TEE-1", "price_cz+b2b", "111");
    let run = c.import(&s.csv()).await;
    assert_eq!(codes(&run), []);
    assert_eq!(c.price(c.shop.czk, c.shop.variants[0]).await, Some(11_100));

    let run = c
        .import("sku,price_cz,price_b2b\nTEE-1,111,112\nTEE-2,113,113\n")
        .await;
    assert_eq!(codes(&run), [(2, "conflicting_value")]);
    assert_eq!(c.price(c.shop.czk, c.shop.variants[0]).await, Some(11_100));
    assert_eq!(c.price(c.shop.czk, c.shop.variants[1]).await, Some(11_300));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_product_takes_its_texts_from_all_its_rows_alike(db: PgPool) {
    let c = setup(db).await;
    let mut s = c.sheet().await;
    assert_eq!(
        s.cell("TEE-2", "title"),
        "",
        "a product states its title once"
    );
    s.set("TEE-1", "title", "Tričko nové");
    s.set("TEE-1", "option1_name", "Míra");
    c.import(&s.csv()).await;
    let tee = c.product_with("TEE-1").await;
    let name = |p: &Product| {
        let t = p.translations.iter().find(|t| t.locale == "cs");
        t.unwrap().name.clone()
    };
    assert_eq!(name(&tee), "Tričko nové");
    assert_eq!(tee.options[0].name_i18n["cs"], "Míra");

    let run = c
        .import("sku,title,price_cz\nTEE-1,Tričko A,\nTEE-2,Tričko B,150\n")
        .await;
    assert_eq!(codes(&run), [(3, "conflicting_value")]);
    assert_eq!(name(&c.product_with("TEE-1").await), "Tričko A");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_import_waits_for_a_save_in_the_admin_and_keeps_it(db: PgPool) {
    let c = setup(db).await;
    let run = c
        .analyzed("sku,brand,price_cz\nTEE-1,Nová značka,150\n")
        .await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    imports::apply(&mut tx, "boss", run.id).await.unwrap();
    tx.commit().await.unwrap();

    let mut admin = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let mut input =
        products::product_input(&products::get(&mut admin, c.shop.product).await.unwrap());
    input.translations[0].name = "Název z administrace".into();
    products::replace(&mut admin, "colleague", c.shop.product, &input)
        .await
        .unwrap();
    let import = tokio::spawn({
        let (db, storage, tenant) = (c.runtime.clone(), c.storage.clone(), c.shop.tenant);
        let fetch = c.fetch.clone();
        async move { imports::run_step(&db, &storage, &fetch, tenant, run.id, "apply").await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!import.is_finished(), "the save holds the product");
    admin.commit().await.unwrap();
    import.await.unwrap().unwrap();

    let after = c.product_with("TEE-1").await;
    assert_eq!(after.translations[0].name, "Název z administrace");
    assert_eq!(after.brand.as_deref(), Some("Nová značka"));
    assert_eq!(c.price(c.shop.czk, c.shop.variants[0]).await, Some(15_000));
}

#[sqlx::test(migrations = "../../migrations")]
async fn stock_reserved_since_the_preview_is_a_mistake_at_apply(db: PgPool) {
    let c = setup(db).await;
    let mut s = c.sheet().await;
    s.set("TEE-1", "stock", "3");
    s.set("TEE-1", "price_cz", "150");
    s.set("TEE-2", "price_cz", "160");
    let run = c.analyzed(&s.csv()).await;
    assert_eq!(run.report.as_ref().unwrap().records, 2);
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let order = MovementRef {
        ref_type: "order",
        ref_id: "since-the-preview",
    };
    inventory::reserve(&mut tx, &order, c.shop.variants[0], 5)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let run = c.step(run.id, "apply").await;
    assert_eq!(run.status, DataImportStatus::Applied);
    assert_eq!(codes(&run), [(2, "below_reserved")]);
    let r = run.report.as_ref().unwrap();
    assert!(r.changes.is_empty() && r.counts.is_empty(), "{r:?}");
    assert_eq!(
        (r.records, r.new, r.existing),
        (1, 0, 1),
        "what was written"
    );
    assert_eq!(
        run.progress.outcomes,
        [("price_changes".to_owned(), 1)].into()
    );
    assert_eq!(
        (run.progress.done, run.report.as_ref().unwrap().invalid_rows),
        (1, 1)
    );
    assert_eq!(c.stock().await, 10);
    assert_eq!(c.price(c.shop.czk, c.shop.variants[0]).await, Some(12_900));
    assert_eq!(c.price(c.shop.czk, c.shop.variants[1]).await, Some(16_000));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_export_shows_one_moment_of_prices_and_stock(db: PgPool) {
    let c = setup(db).await;
    let writer = tokio::spawn({
        let (db, tenant, variant) = (c.runtime.clone(), c.shop.tenant, c.shop.variants[0]);
        let list = c.shop.czk;
        async move {
            for n in 0..1_000_000i32 {
                let mut tx = tenant_tx(&db, tenant).await.unwrap();
                sqlx::query("UPDATE variant_prices SET amount_minor = $1 WHERE variant_id = $2 AND price_list_id = $3")
                    .bind(i64::from(n) * 100)
                    .bind(variant)
                    .bind(list)
                    .execute(&mut *tx)
                    .await
                    .unwrap();
                sqlx::query("UPDATE inventory_levels SET on_hand = $1 WHERE variant_id = $2")
                    .bind(n)
                    .bind(variant)
                    .execute(&mut *tx)
                    .await
                    .unwrap();
                tx.commit().await.unwrap();
            }
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    for _ in 0..30 {
        let mut s = c.sheet().await;
        let price = s.cell("TEE-1", "price_cz").clone();
        let stock = s.cell("TEE-1", "stock").clone();
        assert_eq!(price, format!("{stock}.00"), "both were written together");
    }
    writer.abort();
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_export_stamp_of_another_shop_means_nothing_here(db: PgPool) {
    let c = setup(db.clone()).await;
    let theirs = Ctx {
        owner: db,
        runtime: c.runtime.clone(),
        storage: c.storage.clone(),
        shop: testkit::storefront::shop(&c.runtime, "other").await,
        fetch: c.fetch.clone(),
    };
    let mut s = theirs.sheet().await;
    s.set("TEE-1", "stock", "17");
    theirs.import(&s.csv()).await;
    assert_eq!(theirs.stock().await, 17);

    let stamp = s.headers[s.column("stock_exported")].clone();
    c.import(&format!("sku,stock,{stamp}\nTEE-1,12,10\n")).await;
    assert_eq!(c.stock().await, 12, "their seven pieces are not taken off");
    assert_eq!(theirs.stock().await, 17);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_product_without_a_text_in_the_main_language_can_be_changed(db: PgPool) {
    let c = setup(db).await;
    let mut english = testkit::catalog::product_input("MUG", 1);
    english.translations.retain(|t| t.locale == "en");
    testkit::catalog::create(&c.runtime, c.shop.tenant, &english).await;
    let run = c.import("sku,brand\nMUG-1,Keramika\n").await;
    assert_eq!(codes(&run), []);
    let mug = c.product_with("MUG-1").await;
    assert_eq!(mug.brand.as_deref(), Some("Keramika"));
    assert_eq!(mug.translations.len(), 1);
    c.import("sku,title\nMUG-1,Hrnek\n").await;
    let mug = c.product_with("MUG-1").await;
    assert_eq!(mug.translations.len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_mistake_is_found_at_its_row_of_the_spreadsheet(db: PgPool) {
    let c = setup(db).await;
    let csv = "sku,description,stock\nTEE-1,\"<p>a\nb\nc</p>\",\n,,\nTEE-2,,many\n";
    let run = c.analyzed(csv).await;
    assert_eq!(codes(&run), [(4, "invalid_stock")]);
    assert_eq!(run.report.unwrap().changes[0].line, 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_large_import_waits_until_the_jobs_of_its_last_rows_are_taken(db: PgPool) {
    let c = setup(db).await;
    let rows: String = (0..80).map(|n| format!("Zboží {n},Z-{n},10\n")).collect();
    let run = c.analyzed(&format!("title,sku,price_cz\n{rows}")).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    imports::apply(&mut tx, "boss", run.id).await.unwrap();
    tx.commit().await.unwrap();
    let queue = async |sql: &'static str, reaches: i64| {
        sqlx::query(sql).execute(&c.owner).await.unwrap();
        let asked = std::time::Instant::now();
        let before_the_import_gives_up = std::time::Duration::from_secs(20);
        while asked.elapsed() < before_the_import_gives_up
            && c.count("SELECT count(*) FROM products").await < reaches
        {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
        c.count("SELECT count(*) FROM products").await
    };
    let import = tokio::spawn({
        let (db, storage, tenant) = (c.runtime.clone(), c.storage.clone(), c.shop.tenant);
        let fetch = c.fetch.clone();
        async move { imports::run_step(&db, &storage, &fetch, tenant, run.id, "apply").await }
    });
    let part = queue("SELECT 1", 51).await;
    assert_eq!(part, 51, "its events are not dispatched yet");
    let part = queue(
        "WITH sent AS (UPDATE queue.outbox SET dispatched_at = now())
         SELECT queue.enqueue('events.log', '{}')",
        51,
    )
    .await;
    assert_eq!(part, 51, "a job of its events still waits");
    let all = queue(
        "UPDATE queue.jobs SET status = 'done' WHERE kind = 'events.log'",
        81,
    )
    .await;
    assert_eq!(all, 81);
    import.await.unwrap().unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refused_product_names_all_its_rows_and_blames_none(db: PgPool) {
    let c = setup(db).await;
    let csv = "title,sku,option1_name,option1_value,price_cz\n\
               Tričko,TEE-1,,,150\n\
               Hrnek,H-1,Velikost,Malý,10\n\
               Hrnek,H-2,,Velký,10\n\
               Hrnek,H-3,,Velký,10\n";
    let run = c.analyzed(csv).await;
    let r = run.report.as_ref().unwrap();
    assert_eq!((r.records, r.invalid_rows, r.errors.len()), (1, 3, 1));
    let e = &r.errors[0];
    assert_eq!(e.code, "invalid_variants");
    assert_eq!((e.line, e.rows.as_slice()), (3, &[3, 4, 5][..]));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_preview_shows_a_change_far_back_in_a_description(db: PgPool) {
    let c = setup(db).await;
    let text = |end: &str| format!("<p>{}{end}</p>", "Příjemná bavlna. ".repeat(60));
    c.import(&format!("sku,description\nTEE-1,{}\n", text("Praní 30 °C")))
        .await;
    let run = c
        .analyzed(&format!("sku,description\nTEE-1,{}\n", text("Praní 60 °C")))
        .await;
    let change = &run.report.unwrap().changes[0].fields[0];
    assert!(change.old.ends_with("Praní 30 °C</p>"), "{}", change.old);
    assert!(change.new.ends_with("Praní 60 °C</p>"), "{}", change.new);
    assert!(change.old.starts_with('…') && change.old.chars().count() < 100);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_size_guide_goes_out_and_comes_back_by_its_address(db: PgPool) {
    let c = setup(db).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    for (title, slug) in [("Trička", "velikosti-tricek"), ("Boty", "velikosti-bot")] {
        let page = serde_json::from_value(serde_json::json!({
            "kind": "page",
            "translations": [{ "locale": "cs", "title": title, "slug": slug }],
        }))
        .unwrap();
        commerce::content::create(&mut tx, "boss", &page)
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    let guide_of = async |sku: &str| {
        let guide = c.product_with(sku).await.size_guide_id?;
        let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
        let page = commerce::content::get(&mut tx, guide).await.unwrap();
        Some(page.translations[0].slug.clone())
    };

    let mut sheet = c.sheet().await;
    assert_eq!(sheet.cell("TEE-1", "size_guide"), "");
    sheet.set("TEE-1", "size_guide", "velikosti-tricek");
    c.import(&sheet.csv()).await;
    assert_eq!(guide_of("TEE-1").await.as_deref(), Some("velikosti-tricek"));

    let mut sheet = c.sheet().await;
    assert_eq!(sheet.cell("TEE-1", "size_guide"), "velikosti-tricek");
    sheet.set("TEE-1", "title", "Tričko nové");
    c.import(&sheet.csv()).await;
    sheet.drop_column("size_guide");
    sheet.set("TEE-1", "title", "Tričko novější");
    c.import(&sheet.csv()).await;
    assert_eq!(guide_of("TEE-1").await.as_deref(), Some("velikosti-tricek"));

    let run = c
        .import(
            "title,sku,size_guide\n\
             Boty,B-1,velikosti-bot\n\
             Čepice,C-1,velikosti-cepic\n",
        )
        .await;
    assert_eq!(codes(&run), [(3, "unknown_size_guide")]);
    assert_eq!(guide_of("B-1").await.as_deref(), Some("velikosti-bot"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn guides_at_one_address_in_two_languages_stay_apart_in_the_file(db: PgPool) {
    let c = setup(db).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let mut guides = Vec::new();
    for texts in [
        serde_json::json!([{ "locale": "sk", "title": "Topánky", "slug": "sizes" }]),
        serde_json::json!([
            { "locale": "cs", "title": "Trička", "slug": "sizes" },
            { "locale": "sk", "title": "Tričká", "slug": "tricka" },
        ]),
    ] {
        let page = serde_json::from_value(serde_json::json!({
            "kind": "page", "translations": texts,
        }))
        .unwrap();
        let page = commerce::content::create(&mut tx, "boss", &page)
            .await
            .unwrap();
        guides.push(page.id);
    }
    tx.commit().await.unwrap();
    let (slovak, czech) = (guides[0], guides[1]);

    for (written, guide, exported) in [
        ("sk/sizes", slovak, "sk/sizes"),
        ("sizes", czech, "sizes"),
        ("sk/sizes", slovak, "sk/sizes"),
        ("cs/sizes", czech, "sizes"),
        ("sk/sizes", slovak, "sk/sizes"),
        ("sk/tricka", czech, "sizes"),
    ] {
        let mut sheet = c.sheet().await;
        sheet.set("TEE-1", "size_guide", written);
        c.import(&sheet.csv()).await;
        assert_eq!(c.product_with("TEE-1").await.size_guide_id, Some(guide));
        assert_eq!(c.sheet().await.cell("TEE-1", "size_guide"), exported);
    }

    let run = c
        .import(
            "title,sku,size_guide\n\
             Boty,B-1,cs/tricka\n\
             Čepice,C-1,en/sizes\n\
             Šály,D-1,tricka\n",
        )
        .await;
    assert_eq!(
        codes(&run),
        [
            (2, "unknown_size_guide"),
            (3, "unknown_size_guide"),
            (4, "unknown_size_guide")
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn what_does_not_fit_the_plan_is_imported_as_a_draft(db: PgPool) {
    let c = setup(db).await;
    testkit::subscribed(&c.runtime, c.shop.tenant, "launch").await;
    let most = commerce::plans::PLANS[0].limits.products as i32;
    testkit::catalog::fill(&c.runtime, c.shop.tenant, most - 2).await;
    let csv = "title\tsku\tprice_cz\tstatus\nA\tA-1\t10\tactive\nB\tB-1\t10\tactive\nC\tC-1\t10\tactive\n";
    let run = c.analyzed(csv).await;
    let run = c.step(run.id, "apply").await;
    assert_eq!(run.status, DataImportStatus::Applied, "{:?}", run.error);
    assert_eq!(run.progress.created, 3, "nothing is lost");
    assert_eq!(run.progress.outcomes["over_plan"], 2);
    let status = async |sku| c.product_with(sku).await.status;
    assert_eq!(status("A-1").await, ProductStatus::Active);
    assert_eq!(status("B-1").await, ProductStatus::Draft);

    testkit::subscribed(&c.runtime, c.shop.tenant, "grow").await;
    let run = c.import(csv).await;
    assert_eq!(run.progress.outcomes.get("over_plan"), None);
    assert_eq!(
        status("B-1").await,
        ProductStatus::Active,
        "the same file publishes them"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_import_and_deleting_its_category_do_not_block_each_other(db: PgPool) {
    let c = setup(db).await;
    let csv = "title\tsku\tcategories\tprice_cz\nMug\tM-1\ttrika\t10\n";
    let run = c.analyzed(csv).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    imports::apply(&mut tx, "boss", run.id).await.unwrap();
    tx.commit().await.unwrap();

    let mut prices = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    pricing::refresh_category_sales(&mut prices).await.unwrap();
    let delete = async {
        let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await?;
        commerce::catalog::categories::delete(&mut tx, "boss", c.shop.category).await?;
        tx.commit().await.map_err(platform::Error::from)
    };
    let import = async {
        testkit::until_waiting(&c.owner, 1).await;
        let (db, tenant) = (&c.runtime, c.shop.tenant);
        imports::run_step(db, &c.storage, &c.fetch, tenant, run.id, "apply").await
    };
    let release = async {
        testkit::until_waiting(&c.owner, 2).await;
        prices.commit().await.unwrap();
    };
    let (deleted, imported, ()) = tokio::join!(delete, import, release);
    assert!(
        deleted.is_ok() && imported.is_ok(),
        "{deleted:?} {imported:?}"
    );
}
