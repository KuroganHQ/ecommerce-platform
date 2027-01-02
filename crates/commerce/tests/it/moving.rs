use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{Duration, Utc};
use commerce::catalog::categories::{self, CategoryUpdate};
use commerce::catalog::products::{self, ProductStatus};
use commerce::content::menus::{self, MenuEntry, MenuInput, MenuLink};
use commerce::content::{self, Block, PageInput};
use commerce::moving::reader::{Part, Platform};
use commerce::moving::record::{
    Benefit, Coupon, Data, Decision, Marketing, Menu, MenuItem, Page, PageKind, Place, Price,
    Product, Record, Redirect as OldRedirect, Review, Stock, Target, Text, Tracking, Variant, Vat,
    Visibility,
};
use commerce::moving::report::{PartReport, Report};
use commerce::moving::run::{
    self, Access, FileCheck, Move, MoveStatus, NewFile, NewMove, Parts, Worker,
};
use commerce::moving::source::Way;
use commerce::portability::imports::{
    self, AnalyzeInput, DataImport, DataImportKind, NewDataImport,
};
use commerce::{inventory, media, pricing, privacy};
use object_store::ObjectStoreExt;
use object_store::path::Path;
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::{TenantTx, tenant_tx};
use platform::http::SafeClient;
use sqlx::PgPool;
use testkit::storefront::Shop;
use tokio::sync::Semaphore;
use uuid::Uuid;

const ACTOR: &str = "owner";

fn fixture(name: &str) -> Vec<u8> {
    let root = concat!(env!("CARGO_MANIFEST_DIR"), "/../../fixtures/moving/shoptet");
    std::fs::read(format!("{root}/{name}")).unwrap()
}

fn jpeg(shade: u8) -> Vec<u8> {
    let img = image::RgbImage::from_fn(32, 32, |x, _| image::Rgb([x as u8 * 8, shade, 90]));
    let mut buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Jpeg).unwrap();
    buf.into_inner()
}

#[derive(Clone)]
struct Web {
    files: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    referers: Arc<Mutex<Vec<String>>>,
    slow_asked: Arc<Semaphore>,
    slow_goes: Arc<Semaphore>,
}

impl Default for Web {
    fn default() -> Self {
        Self {
            files: Arc::default(),
            referers: Arc::default(),
            slow_asked: Arc::new(Semaphore::new(0)),
            slow_goes: Arc::new(Semaphore::new(0)),
        }
    }
}

async fn serve(State(web): State<Web>, uri: Uri, headers: HeaderMap) -> Response {
    if let Some(from) = headers.get("referer") {
        let from = from.to_str().unwrap().to_owned();
        web.referers.lock().unwrap().push(from);
    }
    if uri.path() == "/export/moved" {
        return Redirect::temporary("/export/products.xml").into_response();
    }
    if uri.path().starts_with("/slow/") {
        web.slow_asked.add_permits(1);
        web.slow_goes.acquire().await.unwrap().forget();
    }
    match web.files.lock().unwrap().get(uri.path()) {
        Some(bytes) => bytes.clone().into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

struct World {
    owner: PgPool,
    db: PgPool,
    shop: Shop,
    worker: Worker,
    web: Web,
    base: String,
}

impl World {
    async fn new(owner: PgPool) -> Self {
        let db = testkit::runtime_pool(&owner, 8).await;
        let shop = testkit::storefront::shop(&db, "novy").await;
        let web = Web::default();
        let app = Router::new().fallback(serve).with_state(web.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://localhost:{}", listener.local_addr().unwrap().port());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            owner,
            db,
            shop,
            worker: Worker {
                storage: testkit::memory_storage(),
                fetch: SafeClient::new(["localhost".to_owned()]).unwrap(),
                secrets: Some(SecretBox::new(&[7; 32])),
                shopify_url: commerce::moving::shopify::ADMIN_URL.into(),
            },
            web,
            base,
        }
    }

    fn put(&self, path: &str, bytes: Vec<u8>) {
        self.web.files.lock().unwrap().insert(path.into(), bytes);
    }

    async fn tx(&self) -> TenantTx {
        tenant_tx(&self.db, self.shop.tenant).await.unwrap()
    }

    async fn open(&self, address: &str) -> Move {
        let mut tx = self.tx().await;
        let input = NewMove {
            platform: Platform::Shoptet,
            way: Way::Files,
            address: address.into(),
            market_id: self.shop.cz,
        };
        let m = run::create(&mut tx, ACTOR, &input).await.unwrap();
        tx.commit().await.unwrap();
        m
    }

    async fn upload(&self, id: Uuid, kind: &str, bytes: Vec<u8>) -> Result<Move, Error> {
        let mut tx = self.tx().await;
        let file = NewFile {
            name: format!("{kind}.csv"),
            size: bytes.len() as u64,
        };
        run::upload(&mut tx, &self.worker.storage, id, kind, &file).await?;
        let key = Path::from(format!("move-uploads/{}/{id}/{kind}", self.shop.tenant));
        self.worker.storage.private.put(&key, bytes.into()).await?;
        let input = FileCheck::default();
        let m = run::check(&mut tx, &self.worker.storage, id, kind, &input).await?;
        tx.commit().await?;
        Ok(m)
    }

    async fn get(&self, id: Uuid) -> Move {
        run::get(&mut self.tx().await, id).await.unwrap()
    }

    async fn turn(&self, id: Uuid) -> i32 {
        sqlx::query_scalar("SELECT turn FROM shop_moves WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *self.tx().await)
            .await
            .unwrap()
    }

    async fn settle(&self, id: Uuid) -> Move {
        for _ in 0..200 {
            let m = self.get(id).await;
            if !matches!(m.status, MoveStatus::Reading | MoveStatus::Writing) {
                return m;
            }
            let turn = self.turn(id).await;
            run::step(&self.db, &self.worker, self.shop.tenant, id, turn)
                .await
                .unwrap();
        }
        panic!("the move never settles");
    }

    async fn read(&self, id: Uuid) -> Move {
        let mut tx = self.tx().await;
        run::read(&mut tx, ACTOR, id, &Parts::default())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        self.settle(id).await
    }

    async fn write(&self, id: Uuid) -> Move {
        let mut tx = self.tx().await;
        run::write(&mut tx, ACTOR, id).await.unwrap();
        tx.commit().await.unwrap();
        self.settle(id).await
    }

    async fn pictures(&self, id: Uuid) {
        for n in 0..3 {
            let chain = (Uuid::now_v7(), n);
            run::pictures_step(&self.db, &self.worker, self.shop.tenant, id, chain)
                .await
                .unwrap();
            self.encode().await;
        }
    }

    async fn encode(&self) {
        let waiting: Vec<Uuid> =
            sqlx::query_scalar("SELECT id FROM assets WHERE status = 'processing'")
                .fetch_all(&mut *self.tx().await)
                .await
                .unwrap();
        for asset in waiting {
            media::process(&self.db, &self.worker.storage, self.shop.tenant, asset)
                .await
                .unwrap();
        }
    }

    async fn staged(&self, address: &str, records: &[Record]) -> Uuid {
        let m = self.open(address).await;
        self.stage(m.id, records).await;
        m.id
    }

    async fn stage(&self, id: Uuid, records: &[Record]) {
        let mut tx = self.tx().await;
        for (n, part) in Part::ALL.into_iter().enumerate() {
            let of_part = |r: &&Record| {
                matches!(
                    (&r.data, part),
                    (Data::Category(_), Part::Categories)
                        | (Data::Product(_), Part::Products)
                        | (Data::Customer(_), Part::Customers)
                        | (Data::Marketing(_), Part::Marketing)
                        | (Data::Order(_), Part::Orders)
                        | (Data::Page(_), Part::Pages)
                        | (Data::Menu(_), Part::Menus)
                        | (Data::Coupon(_), Part::Coupons)
                        | (Data::Review(_), Part::Reviews)
                        | (Data::Redirect(_), Part::Redirects)
                )
            };
            let lines: Vec<String> = records
                .iter()
                .filter(of_part)
                .map(|r| serde_json::to_string(r).unwrap())
                .collect();
            let key = format!("moves/{}/{id}/records/{n}.ndjson", self.shop.tenant);
            let body = lines.join("\n").into_bytes();
            let path = Path::from(key.as_str());
            self.worker
                .storage
                .private
                .put(&path, body.into())
                .await
                .unwrap();
            sqlx::query(
                "INSERT INTO move_chunks (tenant_id, move_id, number, part, object_key, records)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(self.shop.tenant)
            .bind(id)
            .bind(n as i32)
            .bind(part.as_str())
            .bind(key)
            .bind(lines.len() as i32)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        sqlx::query("UPDATE shop_moves SET status = 'ready' WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn sku(&self, sku: &str) -> Option<(Uuid, Uuid)> {
        sqlx::query_as("SELECT product_id, id FROM variants WHERE sku = $1")
            .bind(sku)
            .fetch_optional(&mut *self.tx().await)
            .await
            .unwrap()
    }

    async fn product(&self, sku: &str) -> products::Product {
        let (id, _) = self.sku(sku).await.unwrap();
        products::get(&mut self.tx().await, id).await.unwrap()
    }

    async fn offer(&self, sku: &str) -> (BTreeMap<String, i64>, i32) {
        let (_, variant) = self.sku(sku).await.unwrap();
        let mut tx = self.tx().await;
        let prices: Vec<(String, i64)> = sqlx::query_as(
            "SELECT l.currency, p.amount_minor FROM variant_prices p
             JOIN price_lists l ON l.id = p.price_list_id WHERE p.variant_id = $1",
        )
        .bind(variant)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        let level = inventory::get(&mut tx, variant).await.unwrap();
        (prices.into_iter().collect(), level.on_hand)
    }

    async fn count(&self, table: &str) -> i64 {
        sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
            .fetch_one(&mut *self.tx().await)
            .await
            .unwrap()
    }

    async fn leads(&self, from: &str) -> Option<String> {
        sqlx::query_scalar("SELECT to_path FROM redirects WHERE from_path = $1")
            .bind(from)
            .fetch_optional(&mut *self.tx().await)
            .await
            .unwrap()
    }

    async fn link(&self, id: Uuid, kind: &str, url: String) -> Result<Move, Error> {
        let mut tx = self.tx().await;
        let access = Access {
            values: BTreeMap::from([(kind.to_owned(), url)]),
        };
        let secrets = self.worker.secrets.as_ref().unwrap();
        let fetch = &self.worker.fetch;
        let m = run::set_access(&mut tx, secrets, fetch, ACTOR, id, &access).await?;
        tx.commit().await?;
        Ok(m)
    }

    async fn files_run(&self, address: &str, files: &[(&str, &str)]) -> Move {
        let m = self.open(address).await;
        for (kind, csv) in files {
            let bytes = csv.as_bytes().to_vec();
            self.upload(m.id, kind, bytes).await.unwrap();
        }
        let read = self.read(m.id).await;
        assert_eq!(read.status, MoveStatus::Ready, "{read:?}");
        read
    }

    async fn daily_orders(&self, csv: &str) -> DataImport {
        let mut tx = self.tx().await;
        let new = NewDataImport {
            kind: DataImportKind::Orders,
            market_id: self.shop.cz,
            upload_size: csv.len() as u64,
            mapping: BTreeMap::new(),
        };
        let storage = &self.worker.storage;
        let made = imports::create(&mut tx, storage, ACTOR, &new)
            .await
            .unwrap();
        let id = made.import.id;
        let key = Path::from(format!("data-import-uploads/{}/{id}.csv", self.shop.tenant));
        let body = csv.as_bytes().to_vec();
        storage.private.put(&key, body.into()).await.unwrap();
        let input = AnalyzeInput::default();
        imports::analyze(&mut tx, ACTOR, id, &input).await.unwrap();
        tx.commit().await.unwrap();
        let (db, fetch, tenant) = (&self.db, &self.worker.fetch, self.shop.tenant);
        imports::run_step(db, storage, fetch, tenant, id, "analyze")
            .await
            .unwrap();
        let mut tx = self.tx().await;
        imports::apply(&mut tx, ACTOR, id).await.unwrap();
        tx.commit().await.unwrap();
        imports::run_step(db, storage, fetch, tenant, id, "apply")
            .await
            .unwrap();
        imports::get(&mut self.tx().await, id).await.unwrap()
    }

    async fn erase(&self, email: &str) {
        let mut tx = self.tx().await;
        let erase = privacy::ErasureRequest {
            email: email.into(),
            confirm_email: email.into(),
        };
        privacy::erase(&mut tx, ACTOR, &erase).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn somebody_waits_for_a_lock(&self) {
        for _ in 0..500 {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM pg_stat_activity
                                WHERE datname = current_database() AND wait_event_type = 'Lock')",
            )
            .fetch_one(&self.owner)
            .await
            .unwrap();
            if waiting {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("nobody waits for a lock");
    }

    async fn stored(&self, id: Uuid) -> Vec<String> {
        let mut found = Vec::new();
        for folder in [
            format!("moves/{}/{id}/files", self.shop.tenant),
            format!("moves/{}/{id}/records", self.shop.tenant),
            format!("move-uploads/{}/{id}", self.shop.tenant),
        ] {
            let folder = Path::from(folder);
            let list = self
                .worker
                .storage
                .private
                .list_with_delimiter(Some(&folder));
            let objects = list.await.unwrap().objects;
            found.extend(objects.into_iter().map(|o| o.location.to_string()));
        }
        found
    }

    async fn delete_private_files(&self, hours_later: i32) {
        let jobs: Vec<serde_json::Value> = sqlx::query_scalar(
            "DELETE FROM queue.jobs WHERE kind = 'privacy.delete_objects'
               AND run_at <= now() + make_interval(hours => $1)
             RETURNING payload->'keys'",
        )
        .bind(hours_later)
        .fetch_all(&self.owner)
        .await
        .unwrap();
        for keys in jobs {
            let keys: Vec<String> = serde_json::from_value(keys).unwrap();
            privacy::delete_objects(&self.worker.storage, self.shop.tenant, &keys)
                .await
                .unwrap();
        }
    }

    fn products_csv(&self) -> String {
        let day = |n| {
            (Utc::now() + Duration::days(n))
                .format("%Y-%m-%d")
                .to_string()
        };
        String::from_utf8(fixture("products-custom.csv"))
            .unwrap()
            .replace("2027-01-02", &day(-1))
            .replace("2027-01-20", &day(9))
            .replace("https://example.com", &self.base)
    }

    async fn whole_shop(&self, id: Uuid) {
        for (kind, name) in [
            ("categories", "categories.csv"),
            ("customers", "customers.csv"),
            ("orders", "orders-rebuilt.csv"),
            ("coupons", "coupons.csv"),
            ("redirects", "redirects.csv"),
            ("newsletter", "newsletter-rebuilt.csv"),
        ] {
            self.upload(id, kind, fixture(name)).await.unwrap();
        }
        let refused = b"email;unsubscribedAt\nodhlaseny@example.com;2026-11-01 10:00:00\n";
        self.upload(id, "unsubscribed", refused.to_vec())
            .await
            .unwrap();
        self.upload(id, "products", self.products_csv().into_bytes())
            .await
            .unwrap();
    }
}

fn part(report: &Report, part: Part) -> &PartReport {
    report
        .get(part)
        .unwrap_or_else(|| panic!("no {part:?} in {report:?}"))
}

fn text(title: &str) -> Text {
    Text {
        locale: "cs".into(),
        title: Some(title.into()),
        ..Text::default()
    }
}

fn record(id: &str, data: Data) -> Record {
    Record {
        id: id.into(),
        old_urls: Vec::new(),
        notes: Vec::new(),
        data,
    }
}

fn czk(amount: &str) -> Price {
    Price {
        currency: "CZK".into(),
        vat: Vat::Included,
        amount: amount.parse_dec(),
        regular: None,
        sale_ends: None,
    }
}

trait Dec {
    fn parse_dec(&self) -> commerce::moving::decimal::Decimal;
}

impl Dec for str {
    fn parse_dec(&self) -> commerce::moving::decimal::Decimal {
        commerce::moving::decimal::Decimal::parse(self).unwrap()
    }
}

fn variant(sku: &str, price: &str, pieces: &str) -> Variant {
    Variant {
        id: sku.into(),
        sku: Some(sku.into()),
        ean: None,
        values: Vec::new(),
        grams: None,
        prices: vec![czk(price)],
        stock: Some(Stock {
            tracking: Tracking::Tracked(pieces.parse_dec()),
            sell_when_out: false,
        }),
        picture: None,
    }
}

fn product(id: &str, title: &str, variants: Vec<Variant>) -> Record {
    record(
        id,
        Data::Product(Product {
            texts: vec![text(title)],
            brand: None,
            visibility: Visibility::Public,
            categories: Vec::new(),
            parameters: Vec::new(),
            options: Vec::new(),
            pictures: Vec::new(),
            variants,
        }),
    )
}

#[sqlx::test(migrations = "../../migrations")]
async fn shoptet_files_become_a_shop(owner: PgPool) {
    let w = World::new(owner).await;
    w.put("/media/mug-blue.jpg", jpeg(10));
    let m = w.open("https://www.example.com/").await;
    assert_eq!(
        (m.address.as_str(), m.status),
        ("www.example.com", MoveStatus::Collecting)
    );
    w.whole_shop(m.id).await;
    let before = (w.count("products").await, w.count("categories").await);

    let read = w.read(m.id).await;
    assert_eq!(read.status, MoveStatus::Ready, "{:?}", read.error);
    let after = (w.count("products").await, w.count("categories").await);
    assert_eq!(before, after, "reading changes nothing");
    assert_eq!(w.count("archived_orders").await, 0);
    let r = &read.report;
    let products = part(r, Part::Products);
    assert_eq!(
        (products.read, products.created, products.active),
        (1, 1, 1)
    );
    assert_eq!(products.examples, ["Glazovaný hrnek"]);
    assert_eq!(products.note_count("sale_price"), 1);
    assert_eq!(products.note_count("old_address_unknown"), 1);
    assert_eq!(part(r, Part::Categories).created, 2);
    let orders = part(r, Part::Orders);
    assert_eq!(orders.sums["CZK"], 33_900);
    assert_eq!(orders.note_count("order_open"), 0);
    assert_eq!(part(r, Part::Coupons).left_out, 1);
    let marketing = part(r, Part::Marketing);
    assert_eq!(marketing.note_count("consent_unproven"), 1);
    assert_eq!(marketing.note_count("consent_refused"), 1);
    assert!(!serde_json::to_string(r).unwrap().contains('@'), "{r:?}");

    let done = w.write(m.id).await;
    assert_eq!(done.status, MoveStatus::Done, "{done:?}");
    assert!(done.result.parts.iter().all(|p| p.complete));
    assert_eq!(part(&done.result, Part::Products).created, 1);

    let mug = w.product("0006-B").await;
    assert_eq!(mug.status, ProductStatus::Active);
    assert_eq!(mug.brand.as_deref(), Some("Juniper Kiln"));
    assert_eq!(mug.translations[0].slug, "glazovany-hrnek");
    assert_eq!(mug.translations[0].short_description, "Hrnek 300 ml");
    assert_eq!(mug.variants.len(), 2);
    assert_eq!(mug.variants[0].weight_g, Some(320));
    assert_eq!(
        mug.variants[0].ean.as_deref(),
        None,
        "the fixture's EAN has a wrong digit"
    );
    assert_eq!(mug.options[0].name_i18n["cs"], "Barva");
    assert_eq!(mug.category_ids.len(), 2, "Hrnky and Dárky");
    assert_eq!(mug.parameters[0].value["cs"], "Kamenina");
    assert_eq!(
        w.offer("0006-B").await,
        ([("CZK".into(), 26_000)].into(), 6)
    );
    assert_eq!(
        w.offer("0006-W").await,
        ([("CZK".into(), 29_000)].into(), 2)
    );
    let crossed: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM variant_prices p JOIN variants v ON v.id = p.variant_id
         WHERE v.product_id = $1 AND p.compare_at_minor IS NOT NULL",
    )
    .bind(mug.id)
    .fetch_one(&mut *w.tx().await)
    .await
    .unwrap();
    assert_eq!(crossed, 0);

    let mut tx = w.tx().await;
    let hrnky: (String, String) = sqlx::query_as(
        "SELECT p.name, t.seo_description FROM category_translations t
         JOIN categories c ON c.id = t.category_id
         JOIN category_translations p ON p.category_id = c.parent_id WHERE t.name = 'Hrnky'",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(hrnky, ("Kuchyně".into(), "Ručně glazované hrnky.".into()));
    let cities: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT a.street, a.country, a.is_default FROM customer_addresses a
         JOIN customers c ON c.id = a.customer_id WHERE c.email = 'mira@example.com'
         ORDER BY a.is_default DESC",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    assert_eq!(
        cities,
        [
            ("Ukázková 12".into(), "CZ".into(), true),
            ("Vzorová 34".into(), "CZ".into(), false)
        ]
    );
    let (number, total, lines, details): (String, i64, serde_json::Value, serde_json::Value) =
        sqlx::query_as("SELECT number, total_minor, lines, details FROM archived_orders")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!((number.as_str(), total), ("2026001042", 33_900));
    assert_eq!(lines.as_array().unwrap().len(), 1, "shipping is not goods");
    assert_eq!(details["shipping"]["amount_minor"], 4_900);
    assert_eq!(details["payment"]["name"], "Kartou");
    let people: Vec<(String, String)> =
        sqlx::query_as("SELECT email, status FROM subscribers ORDER BY email")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    assert_eq!(
        people,
        [("odhlaseny@example.com".into(), "unsubscribed".into())]
    );
    drop(tx);
    assert_eq!(w.count("coupons").await, 0);
    for old in ["/hrnky", "/kategorie/hrnky"] {
        assert_eq!(w.leads(old).await.as_deref(), Some("/c/hrnky"), "{old}");
    }
    assert_eq!(
        w.leads("/stary-hrnek").await.as_deref(),
        Some("/p/glazovany-hrnek")
    );
    assert_eq!(part(&done.result, Part::Marketing).created, 0);
    assert_eq!(part(&done.result, Part::Marketing).left_out, 2);

    let (access, chunks): (Option<Vec<u8>>, i64) = sqlx::query_as(
        "SELECT access, (SELECT count(*) FROM move_chunks) FROM shop_moves WHERE id = $1",
    )
    .bind(m.id)
    .fetch_one(&mut *w.tx().await)
    .await
    .unwrap();
    assert_eq!((access, chunks), (None, 0));
    let deleted: String = sqlx::query_scalar(
        "SELECT string_agg(payload::text, '') FROM queue.jobs WHERE kind = 'privacy.delete_objects'",
    )
    .fetch_one(&w.owner)
    .await
    .unwrap();
    assert!(deleted.contains("files/customers") && deleted.contains("/records/"));

    let chain = (Uuid::now_v7(), 0);
    run::pictures_step(&w.db, &w.worker, w.shop.tenant, m.id, chain)
        .await
        .unwrap();
    let state = w.get(m.id).await.pictures;
    assert_eq!((state.done, state.processing, state.failed), (0, 1, 1));
    w.pictures(m.id).await;
    let mug = w.product("0006-B").await;
    assert_eq!(mug.media.len(), 1);
    assert_eq!(mug.media[0].alt_i18n["cs"], "Modrý hrnek");
    assert_eq!(mug.media[0].variant_sku.as_deref(), Some("0006-B"));
    let state = w.get(m.id).await.pictures;
    assert_eq!((state.done, state.failed, state.waiting), (1, 1, 0));
    assert!(state.failed_examples[0].ends_with("/media/mug-white.jpg"));
    w.put("/media/mug-white.jpg", jpeg(200));
    let mut tx = w.tx().await;
    run::retry_pictures(&mut tx, ACTOR, m.id).await.unwrap();
    tx.commit().await.unwrap();
    w.pictures(m.id).await;
    assert_eq!(w.product("0006-B").await.media.len(), 2);
    assert_eq!(w.get(m.id).await.pictures.failed, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_second_run_brings_what_is_new_and_keeps_our_work(owner: PgPool) {
    let w = World::new(owner).await;
    let shelf = |prices: [&str; 4], pieces: [&str; 4], more: bool| {
        let mut all: Vec<Record> = ["A", "B", "C", "D"]
            .iter()
            .zip(prices.iter().zip(pieces))
            .map(|(sku, (price, n))| {
                product(
                    &format!("id-{sku}"),
                    &format!("Věc {sku}"),
                    vec![variant(sku, price, n)],
                )
            })
            .collect();
        if more {
            all.push(product("id-E", "Věc E", vec![variant("E", "50", "5")]));
        }
        all
    };
    let first = shelf(
        ["100", "100", "100", "100"],
        ["10", "10", "10", "10"],
        false,
    );
    let id = w.staged("stary.example", &first).await;
    assert_eq!(part(&w.write(id).await.result, Part::Products).created, 4);

    let mut tx = w.tx().await;
    let (a, a_variant) = w.sku("A").await.unwrap();
    let before = products::get(&mut tx, a).await.unwrap();
    let mut input = products::product_input(&before);
    input.translations[0].name = "Náš název".into();
    products::replace(&mut tx, ACTOR, a, &input).await.unwrap();
    let (_, b_variant) = w.sku("B").await.unwrap();
    let own = pricing::PriceUpsert {
        reason: Default::default(),
        imported: false,
        items: vec![pricing::PriceItem {
            variant_id: b_variant,
            amount_minor: 7_700,
            compare_at_minor: None,
        }],
    };
    pricing::upsert_prices(&mut tx, ACTOR, w.shop.czk, &own)
        .await
        .unwrap();
    let sold = inventory::MovementRef {
        ref_type: "order",
        ref_id: "1",
    };
    let (_, c_variant) = w.sku("C").await.unwrap();
    inventory::reserve(&mut tx, &sold, c_variant, 1)
        .await
        .unwrap();
    inventory::commit(&mut tx, &sold, c_variant, 1)
        .await
        .unwrap();
    let (d, _) = w.sku("D").await.unwrap();
    products::delete(&mut tx, ACTOR, d).await.unwrap();
    tx.commit().await.unwrap();

    let second = shelf(["120", "120", "100", "100"], ["8", "10", "4", "10"], true);
    let id = w.staged("www.stary.example", &second).await;
    let done = w.write(id).await;
    let products = part(&done.result, Part::Products);
    assert_eq!((products.created, products.updated), (1, 1), "{products:?}");
    assert_eq!(products.note_count("price_kept"), 1);
    assert_eq!(products.note_count("stock_kept"), 1);
    assert_eq!(products.note_count("deleted_here"), 1);
    assert_eq!(w.product("A").await.translations[0].name, "Náš název");
    assert_eq!(w.sku("A").await.unwrap().1, a_variant);
    assert_eq!(w.offer("A").await, ([("CZK".into(), 12_000)].into(), 8));
    assert_eq!(w.offer("B").await.0["CZK"], 7_700);
    assert_eq!(w.offer("C").await.1, 9, "the sold piece does not come back");
    assert_eq!(w.sku("D").await, None, "deleted here stays deleted");
    assert!(w.sku("E").await.is_some());

    let products_now = w.count("products").await;
    let id = w.staged("stary.example", &second).await;
    let done = w.write(id).await;
    let products = part(&done.result, Part::Products);
    assert_eq!((products.created, products.updated), (0, 0), "{products:?}");
    assert_eq!(w.count("products").await, products_now);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_old_shops_with_the_same_ids_do_not_mix(owner: PgPool) {
    let w = World::new(owner).await;
    let one = [product("101", "Svíčka", vec![variant("S-1", "10", "1")])];
    let two = [product("101", "Lampa", vec![variant("L-1", "20", "2")])];
    let id = w.staged("prvni.example", &one).await;
    w.write(id).await;
    let id = w.staged("druhy.example", &two).await;
    let done = w.write(id).await;
    assert_eq!(part(&done.result, Part::Products).created, 1);
    assert_ne!(w.sku("S-1").await.unwrap().0, w.sku("L-1").await.unwrap().0);

    let three = [product(
        "7",
        "Lampa stolní",
        vec![variant("L-1", "99", "50")],
    )];
    let id = w.staged("treti.example", &three).await;
    let done = w.write(id).await;
    let products = part(&done.result, Part::Products);
    assert_eq!((products.adopted, products.left_out), (0, 1));
    assert_eq!(products.note_count("sku_taken"), 1);
    assert_eq!(w.product("L-1").await.variants.len(), 1);
    assert_eq!(w.offer("L-1").await, ([("CZK".into(), 2_000)].into(), 2));

    let csv = "code;name;price;currency;includingVat;stock\nL-1;Lampa stolní;99;CZK;1;50\n";
    let read = w.files_run("ctvrty.example", &[("products", csv)]).await;
    let products = part(&read.report, Part::Products);
    assert_eq!((products.adopted, products.left_out), (0, 1));
    assert_eq!(products.note_count("sku_taken"), 1);
    let mut tx = w.tx().await;
    run::cancel(&mut tx, ACTOR, read.id).await.unwrap();
    tx.commit().await.unwrap();

    let sku: String = sqlx::query_scalar("SELECT sku FROM variants WHERE id = $1")
        .bind(w.shop.variants[0])
        .fetch_one(&mut *w.tx().await)
        .await
        .unwrap();
    let ours = [product("8", "Naše věc", vec![variant(&sku, "99", "50")])];
    let id = w.staged("paty.example", &ours).await;
    let done = w.write(id).await;
    assert_eq!(part(&done.result, Part::Products).adopted, 1);
    assert_eq!(w.offer(&sku).await.0["CZK"], 12_900);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repeated_or_stopped_turn_writes_nothing_twice(owner: PgPool) {
    let w = World::new(owner).await;
    let shelf: Vec<Record> = (0..8)
        .map(|n| {
            product(
                &n.to_string(),
                &format!("Kus {n}"),
                vec![variant(&format!("K-{n}"), "10", "3")],
            )
        })
        .collect();
    let id = w.staged("stary.example", &shelf).await;
    let mut tx = w.tx().await;
    run::write(&mut tx, ACTOR, id).await.unwrap();
    tx.commit().await.unwrap();
    let turn = w.turn(id).await;
    let products = w.count("products").await;
    let step = || run::step(&w.db, &w.worker, w.shop.tenant, id, turn);
    let (a, b) = tokio::join!(step(), step());
    a.unwrap();
    b.unwrap();
    let done = w.settle(id).await;
    let products_part = part(&done.result, Part::Products);
    assert_eq!((products_part.created, products_part.left_out), (8, 0));
    assert_eq!(w.count("products").await, products + 8);
    step().await.unwrap();
    assert_eq!(w.count("products").await, products + 8);

    let more: Vec<Record> = (8..12)
        .map(|n| {
            product(
                &n.to_string(),
                &format!("Kus {n}"),
                vec![variant(&format!("K-{n}"), "10", "3")],
            )
        })
        .collect();
    let id = w.staged("stary.example", &more).await;
    let key = Path::from(format!("moves/{}/{id}/records/1.ndjson", w.shop.tenant));
    let bytes = w
        .worker
        .storage
        .private
        .get(&key)
        .await
        .unwrap()
        .bytes()
        .await
        .unwrap();
    w.worker.storage.private.delete(&key).await.unwrap();
    let mut tx = w.tx().await;
    run::write(&mut tx, ACTOR, id).await.unwrap();
    tx.commit().await.unwrap();
    let turn = w.turn(id).await;
    run::step(&w.db, &w.worker, w.shop.tenant, id, turn)
        .await
        .unwrap_err();
    run::fail(&w.db, w.shop.tenant, (id, turn), "unexpected", "")
        .await
        .unwrap();
    let stopped = w.get(id).await;
    assert_eq!(stopped.status, MoveStatus::Failed);
    assert_eq!(stopped.failed_step.as_deref(), Some("writing"));
    w.worker
        .storage
        .private
        .put(&key, bytes.into())
        .await
        .unwrap();
    let mut tx = w.tx().await;
    run::resume(&mut tx, ACTOR, id).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(w.settle(id).await.status, MoveStatus::Done);
    assert_eq!(w.count("products").await, products + 12);
}

#[sqlx::test(migrations = "../../migrations")]
async fn prices_and_stock_say_what_is_not_known(owner: PgPool) {
    let w = World::new(owner).await;
    let one = |id: &str, change: &dyn Fn(&mut Product)| {
        let mut r = product(id, id, vec![variant(id, "100", "1.5")]);
        if let Data::Product(p) = &mut r.data {
            change(p);
        }
        r
    };
    let net = |rate: Option<&str>| Price {
        vat: Vat::Excluded(rate.map(|r| r.parse_dec())),
        ..czk("100")
    };
    let all = [
        one("NET", &|p| p.variants[0].prices = vec![net(None)]),
        one("BOOK", &|p| p.variants[0].prices = vec![net(Some("12"))]),
        one("FREE", &|p| p.variants[0].prices = vec![czk("0")]),
        one("USD", &|p| {
            p.variants[0].prices[0].currency = "USD".into();
        }),
        one("SHARED", &|p| {
            p.variants[0].stock = Some(Stock {
                tracking: Tracking::Shared("9".parse_dec()),
                sell_when_out: false,
            });
        }),
        one("MAYBE", &|p| p.variants[0].stock = None),
        one("DIGITAL", &|p| {
            p.variants[0].stock = Some(Stock {
                tracking: Tracking::Untracked,
                sell_when_out: false,
            });
        }),
        one("SECRET", &|p| p.visibility = Visibility::Restricted),
        one("bad sku", &|_| ()),
    ];
    let id = w.staged("stary.example", &all).await;
    let done = w.write(id).await;
    assert_eq!(part(&done.result, Part::Products).created, 9, "{done:?}");
    assert_eq!(w.offer("NET").await.0["CZK"], 12_100);
    assert_eq!(w.offer("BOOK").await.0["CZK"], 11_200);
    assert_eq!(w.product("BOOK").await.tax_categories["CZ"], "reduced");
    assert!(w.product("NET").await.tax_categories.is_empty());
    for draft in ["FREE", "USD", "SECRET"] {
        assert_eq!(
            w.product(draft).await.status,
            ProductStatus::Draft,
            "{draft}"
        );
    }
    assert_eq!(w.offer("FREE").await.0.len(), 0, "nothing is given away");
    assert_eq!(w.offer("NET").await.1, 1, "half a piece cannot be sold");
    for unknown in ["SHARED", "MAYBE"] {
        let (_, v) = w.sku(unknown).await.unwrap();
        let level = inventory::get(&mut w.tx().await, v).await.unwrap();
        assert_eq!((level.on_hand, level.track), (0, true), "{unknown}");
    }
    let (_, v) = w.sku("DIGITAL").await.unwrap();
    assert!(!inventory::get(&mut w.tx().await, v).await.unwrap().track);
    assert!(
        w.sku("BAD-SKU").await.is_some(),
        "a code is made from the name"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn content_of_any_platform_finds_its_place(owner: PgPool) {
    let w = World::new(owner).await;
    w.put("/a.jpg", jpeg(1));
    let image = format!("{}/a.jpg", w.base);
    let page = |id: &str, title: &str, kind, published_at| {
        let mut r = record(
            id,
            Data::Page(Page {
                kind,
                texts: vec![Text {
                    html: Some(format!(
                        r#"<p>Viz <a href="https://stary.example/hrnek/">hrnek</a><img src="{image}"></p><script>x</script>"#
                    )),
                    ..text(title)
                }],
                published_at,
                image: None,
            }),
        );
        r.old_urls = vec![format!("/{id}/"), format!("/?p={id}")];
        r
    };
    let now = Utc::now();
    let entry = |target: Target, children| MenuItem {
        labels: BTreeMap::from([("cs".into(), "Odkaz".into())]),
        target,
        children,
    };
    let menu = |place, items| Data::Menu(Menu { place, items });
    let coupon = |code: &str, benefit, minimum: Option<&str>| {
        record(
            code,
            Data::Coupon(Coupon {
                code: code.into(),
                benefit,
                currency: Some("CZK".into()),
                minimum: minimum.map(|m| m.parse_dec()),
                starts_at: None,
                ends_at: None,
                uses_left: Some(5),
            }),
        )
    };
    let review = |id: &str, product: &str| {
        record(
            id,
            Data::Review(Review {
                product: product.into(),
                author: "Mira".into(),
                locale: None,
                rating: 5,
                title: None,
                body: "<p>Pevný &amp; krásný</p>".into(),
                written_at: now - Duration::days(90),
            }),
        )
    };
    let lead = |from: &str, to: &str| {
        record(
            from,
            Data::Redirect(OldRedirect {
                from: from.into(),
                to: to.into(),
            }),
        )
    };
    let mut mug = product("1", "Hrnek", vec![variant("H-1", "10", "1")]);
    mug.old_urls = vec![
        "https://www.stary.example/hrnek/".into(),
        "https://jinde.example/x".into(),
    ];
    let ten = "10".parse_dec();
    let all = [
        mug,
        page("o-nas", "O nás", PageKind::Page, Some(now)),
        page("novinka", "Novinka", PageKind::BlogPost, None),
        record(
            "m1",
            menu(
                Place::Main,
                vec![
                    entry(
                        Target::Product("1".into()),
                        vec![entry(Target::Page("o-nas".into()), vec![])],
                    ),
                    entry(Target::Category("404".into()), vec![]),
                ],
            ),
        ),
        coupon("LETO10", Benefit::Percent(ten), Some("500")),
        coupon("x", Benefit::Percent(ten), None),
        review("r1", "1"),
        review("r2", "404"),
        lead("/starsi/", "/hrnek/"),
        lead("/nejstarsi/", "/starsi/"),
        lead("/pryc/", "/neznamo/"),
    ];
    let id = w.staged("stary.example", &all).await;
    let done = w.write(id).await;
    assert_eq!(done.status, MoveStatus::Done);
    let r = &done.result;
    assert_eq!(part(r, Part::Pages).created, 2);
    assert_eq!(part(r, Part::Pages).note_count("address_with_query"), 2);
    assert_eq!(part(r, Part::Menus).note_count("menu_target_missing"), 1);
    assert_eq!(
        (
            part(r, Part::Coupons).created,
            part(r, Part::Coupons).left_out
        ),
        (1, 1)
    );
    assert_eq!(
        (
            part(r, Part::Reviews).created,
            part(r, Part::Reviews).left_out
        ),
        (1, 1)
    );
    assert_eq!(
        part(r, Part::Redirects).note_count("redirect_target_unknown"),
        1
    );
    assert_eq!(part(r, Part::Products).note_count("address_foreign"), 1);

    for from in ["/hrnek", "/starsi", "/nejstarsi"] {
        assert_eq!(w.leads(from).await.as_deref(), Some("/p/hrnek"), "{from}");
    }
    assert_eq!(w.leads("/o-nas").await.as_deref(), Some("/pages/o-nas"));
    assert_eq!(w.leads("/novinka").await.as_deref(), Some("/blog/novinka"));
    let mut tx = w.tx().await;
    let pages: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT t.slug, p.status, t.blocks::text FROM pages p
         JOIN page_translations t ON t.page_id = p.id WHERE t.slug IN ('o-nas', 'novinka') ORDER BY 1",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    assert_eq!(pages[0].1, "draft");
    assert_eq!(pages[1].1, "published");
    assert!(pages[1].2.contains(r#"href=\"/hrnek/\""#), "{}", pages[1].2);
    assert!(!pages[1].2.contains("script"));
    let (status, verified, body): (String, bool, String) =
        sqlx::query_as("SELECT status, verified, body FROM reviews")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(
        (status.as_str(), verified, body.as_str()),
        ("pending", false, "Pevný & krásný")
    );
    let (code, limit, published): (String, i32, bool) =
        sqlx::query_as("SELECT code, usage_limit, published FROM coupons")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!((code.as_str(), limit, published), ("LETO10", 5, false));
    let main = commerce::content::menus::entries(&mut tx, "main")
        .await
        .unwrap()
        .unwrap();
    assert_eq!((main.len(), main[0].children.len()), (1, 1));
    drop(tx);

    w.pictures(id).await;
    let html: String =
        sqlx::query_scalar("SELECT blocks::text FROM page_translations WHERE slug = 'o-nas'")
            .fetch_one(&mut *w.tx().await)
            .await
            .unwrap();
    assert!(
        html.contains(&format!("src=\\\"/media/{}/", w.shop.tenant)),
        "{html}"
    );
    assert!(!html.contains(&w.base));

    let id = w
        .staged(
            "jiny.example",
            &[record(
                "m9",
                menu(Place::Main, vec![entry(Target::Home, vec![])]),
            )],
        )
        .await;
    let done = w.write(id).await;
    assert_eq!(part(&done.result, Part::Menus).note_count("menu_kept"), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refusal_always_wins_and_a_grant_needs_its_proof(owner: PgPool) {
    let w = World::new(owner).await;
    let say = |email: &str, decision| {
        record(
            email,
            Data::Marketing(Marketing {
                email: email.into(),
                locale: None,
                decision,
            }),
        )
    };
    let at = Utc::now() - Duration::days(30);
    let yes = || Decision::Granted {
        at,
        source: "pokladna".into(),
    };
    let all = [
        say("ano@example.com", yes()),
        say("oba@example.com", yes()),
        say(
            "oba@example.com",
            Decision::Refused {
                at: Some(at - Duration::days(5)),
            },
        ),
        say("ne@example.com", Decision::Refused { at: None }),
        say("ne@example.com", yes()),
        say("snad@example.com", Decision::Unproven),
    ];
    let status = async || -> BTreeMap<String, String> {
        sqlx::query_as::<_, (String, String)>("SELECT email, status FROM subscribers")
            .fetch_all(&mut *w.tx().await)
            .await
            .unwrap()
            .into_iter()
            .collect()
    };
    let id = w.staged("stary.example", &all).await;
    w.write(id).await;
    let now = status().await;
    assert_eq!(
        now.len(),
        3,
        "without a proof nobody is on the list: {now:?}"
    );
    assert_eq!(now["ano@example.com"], "subscribed");
    assert_eq!(now["oba@example.com"], "unsubscribed");
    assert_eq!(now["ne@example.com"], "unsubscribed");
    let mails: i64 = w.count("email_messages").await;
    assert_eq!(mails, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_keeps_its_number_and_never_replaces_another(owner: PgPool) {
    let w = World::new(owner).await;
    let mut tx = w.tx().await;
    sqlx::query(
        "INSERT INTO archived_orders (tenant_id, number, placed_at, email, currency, total_minor)
         VALUES ($1, '2026001042', now(), 'jina@example.com', 'CZK', 100)",
    )
    .bind(w.shop.tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let m = w.open("example.com").await;
    w.upload(m.id, "orders", fixture("orders-rebuilt.csv"))
        .await
        .unwrap();
    w.read(m.id).await;
    w.write(m.id).await;
    let rows = async || -> Vec<(String, String, Option<String>, i64)> {
        sqlx::query_as(
            "SELECT number, email, details->>'number', total_minor FROM archived_orders ORDER BY number",
        )
        .fetch_all(&mut *w.tx().await)
        .await
        .unwrap()
    };
    let now = rows().await;
    assert_eq!(now[0].1, "jina@example.com");
    assert_eq!(
        (now[1].0.as_str(), now[1].2.as_deref()),
        ("M-2026001042", Some("2026001042"))
    );

    let m = w.open("example.com").await;
    let file = String::from_utf8(fixture("orders-rebuilt.csv"))
        .unwrap()
        .replace("339,00", "340,00");
    w.upload(m.id, "orders", file.clone().into_bytes())
        .await
        .unwrap();
    w.read(m.id).await;
    let done = w.write(m.id).await;
    assert_eq!(part(&done.result, Part::Orders).updated, 1);
    let now = rows().await;
    assert_eq!((now.len(), now[1].3), (2, 34_000));

    let mut tx = w.tx().await;
    let data = privacy::access(&mut tx, ACTOR, "mira@example.com")
        .await
        .unwrap();
    assert!(data["archived_orders"][0]["details"]["billing"]["name"] == "Mira Alderová");
    let erase = privacy::ErasureRequest {
        email: "mira@example.com".into(),
        confirm_email: "mira@example.com".into(),
    };
    privacy::erase(&mut tx, ACTOR, &erase).await.unwrap();
    tx.commit().await.unwrap();
    let m = w.open("example.com").await;
    let file = file.replace("340,00", "341,00");
    w.upload(m.id, "orders", file.into_bytes()).await.unwrap();
    w.read(m.id).await;
    w.write(m.id).await;
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT email || coalesce(details::text, '') || coalesce(name, '') FROM archived_orders
         WHERE number = 'M-2026001042'",
    )
    .fetch_all(&mut *w.tx().await)
    .await
    .unwrap();
    assert_eq!(left, ["erased@erased.invalid"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn files_are_recognized_or_refused_before_reading(owner: PgPool) {
    let w = World::new(owner).await;
    let m = w.open("example.com").await;
    let code = |r: Result<Move, Error>| r.unwrap_err().code().to_owned();
    assert_eq!(
        code(w.upload(m.id, "products", b"PK\x03\x04".to_vec()).await),
        "file_is_spreadsheet"
    );
    assert_eq!(
        code(w.upload(m.id, "orders", b"<?xml?><a/>".to_vec()).await),
        "file_must_be_csv"
    );

    let read = w
        .upload(m.id, "products", fixture("products-custom-cp1250.csv"))
        .await
        .unwrap();
    assert_eq!(read.files["products"].encoding, "windows-1250");
    assert_eq!(read.files["products"].missing.len(), 0);

    let orders = "Cislo;Kdy;Zaplaceno;E-mail\n1;2026-12-01 10:00;100,00;a@example.com\n";
    let read = w
        .upload(m.id, "orders", orders.as_bytes().to_vec())
        .await
        .unwrap();
    assert_eq!(read.files["orders"].missing, ["code", "date", "total"]);
    let mut tx = w.tx().await;
    let refused = run::read(&mut tx, ACTOR, m.id, &Parts::default()).await;
    assert_eq!(refused.unwrap_err().code(), "columns_missing");
    let chosen = FileCheck {
        columns: [("code", "Cislo"), ("date", "Kdy"), ("total", "Zaplaceno")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into(),
    };
    let read = run::check(&mut tx, &w.worker.storage, m.id, "orders", &chosen)
        .await
        .unwrap();
    assert!(read.files["orders"].missing.is_empty());
    tx.commit().await.unwrap();
    let read = w.read(m.id).await;
    assert_eq!(
        part(&read.report, Part::Products).examples,
        ["Glazovaný hrnek"]
    );
    assert_eq!(part(&read.report, Part::Orders).sums["CZK"], 10_000);
    assert_eq!(part(&read.report, Part::Orders).note_count("order_open"), 1);

    let mut tx = w.tx().await;
    let second = NewMove {
        platform: Platform::Shoptet,
        way: Way::Files,
        address: "jiny.example".into(),
        market_id: w.shop.cz,
    };
    assert_eq!(
        run::create(&mut tx, ACTOR, &second)
            .await
            .unwrap_err()
            .code(),
        "move_open"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_permanent_link_is_sealed_and_read(owner: PgPool) {
    let w = World::new(owner).await;
    w.put("/export/products.xml", fixture("products-complete.xml"));
    w.put("/export/login", b"<!DOCTYPE html><html>".to_vec());
    let m = w.open("example.com").await;
    let link = async |name: &str, url: String| w.link(m.id, name, url).await;
    for bad in [
        "http://intranet.example/x",
        "https://10.0.0.1/x",
        "file:///etc/passwd",
    ] {
        assert_eq!(
            link("products", bad.into()).await.unwrap_err().code(),
            "invalid_link",
            "{bad}"
        );
    }
    let secret = format!("{}/export/moved?hash=tajne123", w.base);
    let set = link("products", secret).await.unwrap();
    assert_eq!(set.access, ["products"]);
    let everywhere: String = sqlx::query_scalar(
        "SELECT (SELECT string_agg(to_jsonb(m)::text, '') FROM shop_moves m)
             || (SELECT string_agg(a.diff::text, '') FROM audit_log a)",
    )
    .fetch_one(&mut *w.tx().await)
    .await
    .unwrap();
    assert!(!everywhere.contains("tajne123") && !format!("{set:?}").contains("tajne123"));

    let read = w.read(m.id).await;
    assert_eq!(read.status, MoveStatus::Ready, "{read:?}");
    let told = w.web.referers.lock().unwrap().clone();
    assert_eq!(told, [""; 0], "a redirect does not learn the link");
    assert_eq!(
        part(&read.report, Part::Products).examples,
        ["Glazovaný hrnek"]
    );
    link("products", format!("{}/export/login", w.base))
        .await
        .unwrap();
    let read = w.read(m.id).await;
    assert_eq!(
        (read.status, read.error.as_deref()),
        (MoveStatus::Failed, Some("file_is_web_page"))
    );
    link("products", format!("{}/export/products.xml", w.base))
        .await
        .unwrap();
    w.read(m.id).await;
    w.write(m.id).await;
    let mug = w.product("0006-B").await;
    assert_eq!(mug.variants.len(), 2);
    assert_eq!(
        w.leads("/glazovany-hrnek").await.as_deref(),
        Some("/p/glazovany-hrnek")
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unfinished_move_ends_with_its_files(owner: PgPool) {
    let w = World::new(owner).await;
    let m = w.open("example.com").await;
    w.upload(m.id, "customers", fixture("customers.csv"))
        .await
        .unwrap();
    assert_eq!(run::expire(&w.db, w.shop.tenant).await.unwrap(), 0);
    let old = |days: i32| {
        sqlx::query("UPDATE shop_moves SET updated_at = now() - make_interval(days => $1)")
            .bind(days)
    };
    let mut tx = w.tx().await;
    old(31).execute(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(run::expire(&w.db, w.shop.tenant).await.unwrap(), 1);
    assert_eq!(w.get(m.id).await.status, MoveStatus::Cancelled);

    let m = w.open("example.com").await;
    w.upload(m.id, "customers", fixture("customers.csv"))
        .await
        .unwrap();
    let mut tx = w.tx().await;
    run::read(&mut tx, ACTOR, m.id, &Parts::default())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let erase = privacy::ErasureRequest {
        email: "mira@example.com".into(),
        confirm_email: "mira@example.com".into(),
    };
    let refused = privacy::erase(&mut w.tx().await, ACTOR, &erase).await;
    assert_eq!(refused.unwrap_err().code(), "erasure_blocked");
    w.settle(m.id).await;
    let mut tx = w.tx().await;
    privacy::erase(&mut tx, ACTOR, &erase).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(w.get(m.id).await.status, MoveStatus::Cancelled);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_large_move_leaves_room_for_the_pictures_of_others(owner: PgPool) {
    let w = World::new(owner).await;
    let shelf: Vec<Record> = (0..40)
        .map(|n| {
            let sku = format!("P-{n}");
            w.put(&format!("/{n}.jpg"), jpeg(n));
            let mut r = product(&sku, &sku, vec![variant(&sku, "10", "1")]);
            if let Data::Product(p) = &mut r.data {
                p.pictures = vec![commerce::moving::record::Picture {
                    url: format!("{}/{n}.jpg", w.base),
                    alt: None,
                }];
            }
            r
        })
        .collect();
    let id = w.staged("stary.example", &shelf).await;
    w.write(id).await;
    let turn = async || {
        let chain = (Uuid::now_v7(), 0);
        run::pictures_step(&w.db, &w.worker, w.shop.tenant, id, chain)
            .await
            .unwrap();
        w.get(id).await.pictures
    };
    let after = turn().await;
    assert_eq!((after.processing, after.waiting), (20, 20));
    assert_eq!(turn().await.processing, 20, "none is added while they wait");
    w.web.files.lock().unwrap().remove("/39.jpg");
    let next = w.staged("stary.example", &shelf).await;
    w.write(next).await;
    for _ in 0..3 {
        w.pictures(next).await;
    }
    let after = w.get(next).await.pictures;
    assert_eq!((after.processing, after.waiting, after.failed), (0, 0, 1));
    let shown: i64 = w.count("product_media").await;
    assert_eq!(shown, 39, "the next run takes over what the last one left");
}

const HEAD: &str = "code;name;price;currency;includingVat;stock\n";

#[sqlx::test(migrations = "../../migrations")]
async fn the_daily_import_does_not_replace_a_moved_order(owner: PgPool) {
    let w = World::new(owner).await;
    let orders = String::from_utf8(fixture("orders-rebuilt.csv")).unwrap();
    let m = w.files_run("example.com", &[("orders", &orders)]).await;
    w.write(m.id).await;
    let daily = "order_number,placed_at,email,currency,total\n\
                 2026001042,2026-12-01,petr@example.com,CZK,100\n\
                 77,2026-12-01,petr@example.com,CZK,50\n";
    let run = w.daily_orders(daily).await;
    let report = run.report.unwrap();
    assert_eq!((report.new, report.existing), (1, 0), "{report:?}");
    assert_eq!((report.records, report.invalid_rows), (1, 1));
    assert_eq!(report.counts["number_taken"], 1);
    assert_eq!(
        (report.errors[0].line, report.errors[0].code.as_str()),
        (2, "number_taken")
    );
    assert_eq!((run.progress.created, run.progress.updated), (1, 0));
    assert_eq!(run.progress.outcomes["number_taken"], 1);

    let of = async |email: &str| {
        let data = privacy::access(&mut w.tx().await, ACTOR, email)
            .await
            .unwrap();
        data["archived_orders"].as_array().unwrap().clone()
    };
    let (mira, petr) = (of("mira@example.com").await, of("petr@example.com").await);
    assert_eq!((mira.len(), petr.len()), (1, 1));
    assert_eq!(mira[0]["details"]["billing"]["name"], "Mira Alderová");
    assert_eq!(petr[0]["number"], "77");
    assert!(!petr[0].to_string().contains("Mira"));

    w.erase("petr@example.com").await;
    assert_eq!(of("mira@example.com").await, mira);
    w.erase("mira@example.com").await;
    w.daily_orders(daily).await;
    let moved: (String, Option<serde_json::Value>) =
        sqlx::query_as("SELECT email, details FROM archived_orders WHERE number = '2026001042'")
            .fetch_one(&mut *w.tx().await)
            .await
            .unwrap();
    assert_eq!(moved, ("erased@erased.invalid".into(), None));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_file_that_says_no_stock_number_changes_none(owner: PgPool) {
    let w = World::new(owner).await;
    let first = format!("{HEAD}A;Hrnek;100;CZK;1;5\n");
    let m = w.files_run("example.com", &[("products", &first)]).await;
    w.write(m.id).await;
    assert_eq!(w.offer("A").await.1, 5);
    for without in [
        "code;name;price;currency;includingVat\nA;Hrnek;100;CZK;1\n".to_owned(),
        format!("{HEAD}A;Hrnek;100;CZK;1;\n"),
    ] {
        let m = w.files_run("example.com", &[("products", &without)]).await;
        let done = w.write(m.id).await;
        assert_eq!(w.offer("A").await.1, 5, "{without}");
        let products = part(&done.result, Part::Products);
        assert_eq!((products.known, products.updated), (1, 0), "{without}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_made_here_while_the_run_writes_is_kept(owner: PgPool) {
    let w = World::new(owner).await;
    let shelf = |price, pieces| [product("1", "Hrnek", vec![variant("A", price, pieces)])];
    let id = w.staged("stary.example", &shelf("100", "10")).await;
    w.write(id).await;
    let (_, sold) = w.sku("A").await.unwrap();

    let id = w.staged("stary.example", &shelf("120", "10")).await;
    let mut here = w.tx().await;
    let own = pricing::PriceUpsert {
        reason: Default::default(),
        imported: false,
        items: vec![pricing::PriceItem {
            variant_id: sold,
            amount_minor: 7_700,
            compare_at_minor: None,
        }],
    };
    pricing::upsert_prices(&mut here, ACTOR, w.shop.czk, &own)
        .await
        .unwrap();
    let (done, ()) = tokio::join!(w.write(id), async {
        w.somebody_waits_for_a_lock().await;
        here.commit().await.unwrap();
    });
    assert_eq!(w.offer("A").await.0["CZK"], 7_700);
    assert_eq!(
        part(&done.result, Part::Products).note_count("price_kept"),
        1
    );

    let id = w.staged("stary.example", &shelf("120", "8")).await;
    let mut here = w.tx().await;
    let count = inventory::Adjustment {
        delta: None,
        on_hand: Some(9),
        note: None,
    };
    inventory::adjust(&mut here, ACTOR, sold, "count", &count)
        .await
        .unwrap();
    let (done, ()) = tokio::join!(w.write(id), async {
        w.somebody_waits_for_a_lock().await;
        here.commit().await.unwrap();
    });
    assert_eq!(w.offer("A").await.1, 9);
    assert_eq!(
        part(&done.result, Part::Products).note_count("stock_kept"),
        1
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cancelled_run_stays_cancelled_and_leaves_no_file(owner: PgPool) {
    let w = World::new(owner).await;
    w.put("/slow/customers.csv", fixture("customers.csv"));
    let begin = async |id: Uuid| {
        let mut tx = w.tx().await;
        run::read(&mut tx, ACTOR, id, &Parts::default())
            .await
            .unwrap();
        tx.commit().await.unwrap();
        w.turn(id).await
    };
    let chunks = async || w.count("move_chunks").await;

    let m = w.open("example.com").await;
    w.link(m.id, "customers", format!("{}/slow/customers.csv", w.base))
        .await
        .unwrap();
    let turn = begin(m.id).await;
    let (late, ()) = tokio::join!(
        run::step(&w.db, &w.worker, w.shop.tenant, m.id, turn),
        async {
            w.web.slow_asked.acquire().await.unwrap().forget();
            let mut tx = w.tx().await;
            run::cancel(&mut tx, ACTOR, m.id).await.unwrap();
            tx.commit().await.unwrap();
            w.delete_private_files(0).await;
            w.web.slow_goes.add_permits(1);
        }
    );
    late.unwrap();
    let now = w.get(m.id).await;
    assert_eq!((now.status, now.files.len()), (MoveStatus::Cancelled, 0));
    assert_eq!(w.stored(m.id).await.len(), 1, "the late download arrived");
    w.delete_private_files(1).await;
    assert_eq!(w.stored(m.id).await, [""; 0]);

    let m = w.open("example.com").await;
    w.upload(m.id, "customers", fixture("customers.csv"))
        .await
        .unwrap();
    let turn = begin(m.id).await;
    let mut ends = w.tx().await;
    run::cancel(&mut ends, ACTOR, m.id).await.unwrap();
    let (late, ()) = tokio::join!(
        run::step(&w.db, &w.worker, w.shop.tenant, m.id, turn),
        async {
            w.somebody_waits_for_a_lock().await;
            ends.commit().await.unwrap();
        }
    );
    late.unwrap();
    assert_eq!(w.get(m.id).await.status, MoveStatus::Cancelled);
    assert_eq!(chunks().await, 0);
    w.delete_private_files(1).await;
    assert_eq!(w.stored(m.id).await, [""; 0]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_changed_file_needs_a_new_reading(owner: PgPool) {
    let w = World::new(owner).await;
    let old = format!("{HEAD}A;Hrnek;100;CZK;1;5\n");
    let m = w.files_run("example.com", &[("products", &old)]).await;
    let refused = async || {
        let now = w.get(m.id).await;
        assert_eq!(now.status, MoveStatus::Collecting);
        assert!(now.report.parts.is_empty(), "{now:?}");
        let code = run::write(&mut w.tx().await, ACTOR, m.id).await;
        assert_eq!(code.unwrap_err().code(), "move_not_ready");
    };
    let new = format!("{HEAD}B;Talíř;200;CZK;1;5\n");
    w.upload(m.id, "products", new.into_bytes()).await.unwrap();
    refused().await;
    w.read(m.id).await;
    let mut tx = w.tx().await;
    let columns = FileCheck {
        columns: BTreeMap::from([("stock".into(), "stock".into())]),
    };
    run::check(&mut tx, &w.worker.storage, m.id, "products", &columns)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    refused().await;
    w.upload(m.id, "customers", fixture("customers.csv"))
        .await
        .unwrap();
    w.read(m.id).await;
    let mut tx = w.tx().await;
    run::remove_file(&mut tx, m.id, "customers").await.unwrap();
    tx.commit().await.unwrap();
    refused().await;
    w.read(m.id).await;
    w.link(m.id, "customers", String::new()).await.unwrap();
    refused().await;
    w.read(m.id).await;
    w.write(m.id).await;
    assert!(w.sku("A").await.is_none() && w.sku("B").await.is_some());
    assert_eq!(w.count("customers").await, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_picture_counts_when_the_shop_can_show_it(owner: PgPool) {
    let w = World::new(owner).await;
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(64, 64, image::Rgb([9, 90, 200]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let broken = png.into_inner()[..60].to_vec();
    w.put("/a.png", broken.clone());
    let mut thing = product("1", "Hrnek", vec![variant("A", "10", "1")]);
    if let Data::Product(p) = &mut thing.data {
        p.pictures = vec![commerce::moving::record::Picture {
            url: format!("{}/a.png", w.base),
            alt: None,
        }];
    }
    let id = w.staged("stary.example", &[thing]).await;
    w.write(id).await;
    w.pictures(id).await;
    let now = w.get(id).await.pictures;
    assert_eq!((now.done, now.processing, now.failed), (0, 0, 1));
    assert!(now.failed_examples[0].ends_with("/a.png"));

    let retry = async || {
        let mut tx = w.tx().await;
        run::retry_pictures(&mut tx, ACTOR, id).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(w.get(id).await.pictures.waiting, 1);
        w.pictures(id).await;
        w.get(id).await.pictures
    };
    assert_eq!(retry().await.failed, 1, "still broken there");
    w.put("/a.png", jpeg(10));
    let now = retry().await;
    assert_eq!((now.done, now.failed), (1, 0));
    assert_eq!(w.product("A").await.media.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_chains_of_picture_jobs_bring_a_picture_once(owner: PgPool) {
    let w = World::new(owner).await;
    w.put("/slow/a.jpg", jpeg(10));
    let mut thing = product("1", "Hrnek", vec![variant("A", "10", "1")]);
    if let Data::Product(p) = &mut thing.data {
        p.pictures = vec![commerce::moving::record::Picture {
            url: format!("{}/slow/a.jpg", w.base),
            alt: None,
        }];
    }
    let id = w.staged("stary.example", &[thing]).await;
    w.write(id).await;
    let chain = || {
        let job = (Uuid::now_v7(), 0);
        run::pictures_step(&w.db, &w.worker, w.shop.tenant, id, job)
    };
    let (first, second, ()) = tokio::join!(
        chain(),
        async {
            w.web.slow_asked.acquire().await.unwrap().forget();
            chain().await
        },
        async {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            w.web.slow_goes.add_permits(2);
        }
    );
    first.unwrap();
    second.unwrap();
    assert_eq!(w.product("A").await.media.len(), 1);
    let copies: i64 = sqlx::query_scalar("SELECT count(*) FROM assets WHERE filename = 'a.jpg'")
        .fetch_one(&mut *w.tx().await)
        .await
        .unwrap();
    assert_eq!(copies, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_erased_person_does_not_come_back_with_something_new(owner: PgPool) {
    let w = World::new(owner).await;
    let customers = String::from_utf8(fixture("customers.csv")).unwrap();
    let orders = String::from_utf8(fixture("orders-rebuilt.csv")).unwrap();
    let m = w.files_run("example.com", &[("orders", &orders)]).await;
    w.write(m.id).await;
    w.erase("mira@example.com").await;
    let kept: String = sqlx::query_scalar("SELECT to_jsonb(s)::text FROM move_sources s")
        .fetch_one(&mut *w.tx().await)
        .await
        .unwrap();
    assert!(!kept.contains("mira"));

    let more = orders.replace("2026001042", "2026001043");
    let refused = "email;date\nMira@Example.com;2026-12-20 10:00:00\n";
    let files = [
        ("customers", customers.as_str()),
        ("orders", &more),
        ("unsubscribed", refused),
    ];
    let m = w.files_run("www.example.com", &files).await;
    let done = w.write(m.id).await;
    for kind in [Part::Customers, Part::Orders, Part::Marketing] {
        for report in [&m.report, &done.result] {
            let p = part(report, kind);
            assert_eq!((p.created, p.left_out), (0, 1), "{kind:?}: {p:?}");
            assert_eq!(p.note_count("erased_here"), 1, "{kind:?}");
        }
    }
    for table in ["customers", "subscribers"] {
        assert_eq!(w.count(table).await, 0, "{table}");
    }
    assert_eq!(w.count("archived_orders").await, 1);
    let somewhere: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM archived_orders a WHERE to_jsonb(a)::text ILIKE '%mira%')
             OR EXISTS (SELECT 1 FROM move_mappings m WHERE to_jsonb(m)::text ILIKE '%mira%')",
    )
    .fetch_one(&mut *w.tx().await)
    .await
    .unwrap();
    assert!(!somewhere);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_preview_of_a_second_run_says_what_will_change(owner: PgPool) {
    let w = World::new(owner).await;
    let shelf = |prices: [&str; 5], pieces: [&str; 5]| {
        let rows = ["A", "B", "C", "D", "E"].iter().zip(prices).zip(pieces);
        rows.fold(HEAD.to_owned(), |csv, ((sku, price), n)| {
            format!("{csv}{sku};Věc {sku};{price};CZK;1;{n}\n")
        })
    };
    let categories = String::from_utf8(fixture("categories.csv")).unwrap();
    let first = shelf(["100"; 5], ["10"; 5]);
    let files = [("products", first.as_str()), ("categories", &categories)];
    let m = w.files_run("example.com", &files).await;
    w.write(m.id).await;
    let mut tx = w.tx().await;
    let own = pricing::PriceUpsert {
        reason: Default::default(),
        imported: false,
        items: vec![pricing::PriceItem {
            variant_id: w.sku("B").await.unwrap().1,
            amount_minor: 7_700,
            compare_at_minor: None,
        }],
    };
    pricing::upsert_prices(&mut tx, ACTOR, w.shop.czk, &own)
        .await
        .unwrap();
    let count = inventory::Adjustment {
        delta: None,
        on_hand: Some(9),
        note: None,
    };
    let (_, c) = w.sku("C").await.unwrap();
    inventory::adjust(&mut tx, ACTOR, c, "count", &count)
        .await
        .unwrap();
    let (d, _) = w.sku("D").await.unwrap();
    products::delete(&mut tx, ACTOR, d).await.unwrap();
    sqlx::query(
        "DELETE FROM categories WHERE id = (SELECT category_id FROM category_translations
                                            WHERE name = 'Hrnky')",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let second = shelf(
        ["120", "120", "100", "120", "100"],
        ["8", "10", "4", "4", "10"],
    );
    let files = [("products", second.as_str()), ("categories", &categories)];
    let m = w.files_run("example.com", &files).await;
    assert_eq!(w.offer("A").await, ([("CZK".into(), 10_000)].into(), 10));
    let done = w.write(m.id).await;
    for report in [&m.report, &done.result] {
        let p = part(report, Part::Products);
        assert_eq!((p.updated, p.known, p.left_out), (1, 3, 1), "{p:?}");
        for (code, n) in [
            ("price_changes", 1),
            ("stock_changes", 1),
            ("price_kept", 1),
            ("stock_kept", 1),
            ("deleted_here", 1),
        ] {
            assert_eq!(p.note_count(code), n, "{code}: {p:?}");
        }
        assert_eq!(part(report, Part::Categories).note_count("deleted_here"), 1);
    }
    assert_eq!(w.offer("A").await, ([("CZK".into(), 12_000)].into(), 8));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_link_with_unknown_columns_waits_for_them(owner: PgPool) {
    let w = World::new(owner).await;
    let orders = "Cislo;Kdy;Zaplaceno;E-mail\n1;2026-12-01 10:00;100,00;a@example.com\n";
    w.put("/export/orders.csv", orders.into());
    let m = w.open("example.com").await;
    w.link(m.id, "orders", format!("{}/export/orders.csv", w.base))
        .await
        .unwrap();
    let stopped = w.read(m.id).await;
    assert_eq!(
        (stopped.status, stopped.error.as_deref()),
        (MoveStatus::Failed, Some("columns_missing"))
    );
    assert_eq!(stopped.files["orders"].missing, ["code", "date", "total"]);
    let on = run::resume(&mut w.tx().await, ACTOR, m.id).await;
    assert_eq!(on.unwrap_err().code(), "columns_missing");
    let chosen = FileCheck {
        columns: [("code", "Cislo"), ("date", "Kdy"), ("total", "Zaplaceno")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into(),
    };
    let mut tx = w.tx().await;
    run::check(&mut tx, &w.worker.storage, m.id, "orders", &chosen)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let read = w.read(m.id).await;
    assert_eq!(part(&read.report, Part::Orders).sums["CZK"], 10_000);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_newest_word_about_the_newsletter_counts(owner: PgPool) {
    let w = World::new(owner).await;
    let refused = |days: i64| {
        let at = Utc::now() - Duration::days(days);
        let decision = Decision::Refused { at: Some(at) };
        [record(
            "ne@example.com",
            Data::Marketing(Marketing {
                email: "ne@example.com".into(),
                locale: None,
                decision,
            }),
        )]
    };
    let status = async || -> String {
        sqlx::query_scalar("SELECT status FROM subscribers")
            .fetch_one(&mut *w.tx().await)
            .await
            .unwrap()
    };
    let first = refused(30);
    let id = w.staged("stary.example", &first).await;
    w.write(id).await;
    assert_eq!(status().await, "unsubscribed");
    let mut tx = w.tx().await;
    sqlx::query(
        "INSERT INTO consent_records (tenant_id, subject_type, subject_id, purpose, granted,
                                      text_version, source, at)
         VALUES ($1, 'email', 'ne@example.com', 'email_marketing', true, 'v1', 'web',
                 now() - interval '20 days')",
    )
    .bind(w.shop.tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE subscribers SET status = 'subscribed'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let id = w.staged("stary.example", &first).await;
    w.write(id).await;
    assert_eq!(status().await, "subscribed", "signed up here after that");
    let id = w.staged("stary.example", &refused(10)).await;
    w.write(id).await;
    assert_eq!(status().await, "unsubscribed", "said no there after that");

    let mut tx = w.tx().await;
    sqlx::query(
        "WITH account AS (INSERT INTO customers (tenant_id, email, locale)
                          VALUES ($1, 'ne@example.com', 'cs') RETURNING id)
         INSERT INTO consent_records (tenant_id, subject_type, subject_id, purpose, granted,
                                      text_version, source, at)
         SELECT $1, 'customer', id::text, 'email_marketing', true, 'v1', 'web',
                now() - interval '5 days' FROM account",
    )
    .bind(w.shop.tenant)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE subscribers SET status = 'subscribed'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let id = w.staged("stary.example", &refused(7)).await;
    w.write(id).await;
    assert_eq!(
        status().await,
        "subscribed",
        "agreed in the account after that"
    );
    let id = w.staged("stary.example", &refused(3)).await;
    w.write(id).await;
    assert_eq!(status().await, "unsubscribed");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_file_is_read_as_the_merchant_matched_it(owner: PgPool) {
    let w = World::new(owner).await;
    let m = w.open("example.com").await;
    let csv = format!(
        "code;name;price;currency;includingVat;Obrázek\nA;Hrnek;100;CZK;1;{}/a.jpg\n",
        w.base
    );
    w.upload(m.id, "products", csv.into_bytes()).await.unwrap();
    let mut tx = w.tx().await;
    let chosen = FileCheck {
        columns: BTreeMap::from([("image".into(), "Obrázek".into())]),
    };
    run::check(&mut tx, &w.worker.storage, m.id, "products", &chosen)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let read = w.read(m.id).await;
    let products = part(&read.report, Part::Products);
    assert_eq!((products.created, products.pictures), (1, 1));

    let item = |more: &str| {
        format!(
            "<?xml version=\"1.0\" encoding=\"utf-8\"?><SHOP><SHOPITEM><NAME>Hrnek</NAME>\
             <CODE>A</CODE><CURRENCY>CZK</CURRENCY><VAT>21</VAT><PRICE_VAT>121</PRICE_VAT>{more}\
             </SHOPITEM></SHOP>"
        )
    };
    for (more, assumed) in [("", 0), ("<ACTION_PRICE>99</ACTION_PRICE>", 1)] {
        w.upload(m.id, "products", item(more).into_bytes())
            .await
            .unwrap();
        let read = w.read(m.id).await;
        let products = part(&read.report, Part::Products);
        assert_eq!(products.note_count("sale_price"), assumed, "{products:?}");
        assert_eq!(products.note_count("vat_assumed"), assumed, "{products:?}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn products_over_the_plan_arrive_as_drafts(owner: PgPool) {
    let w = World::new(owner).await;
    testkit::subscribed(&w.db, w.shop.tenant, "launch").await;
    let active = async || -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM products WHERE status = 'active'")
            .fetch_one(&mut *w.tx().await)
            .await
            .unwrap()
    };
    let most = commerce::plans::PLANS[0].limits.products;
    let free = i32::try_from(most - 2 - active().await).unwrap();
    testkit::catalog::fill(&w.db, w.shop.tenant, free).await;
    let rows: String = ["A", "B", "C", "D", "E"]
        .map(|sku| format!("{sku};Věc {sku};100;CZK;1;5\n"))
        .concat();
    let files = [("products", format!("{HEAD}{rows}"))];
    let files = files.each_ref().map(|(kind, csv)| (*kind, csv.as_str()));
    let m = w.files_run("example.com", &files).await;
    let done = w.write(m.id).await;
    for report in [&m.report, &done.result] {
        let p = part(report, Part::Products);
        assert_eq!((p.created, p.active), (5, 2), "{p:?}");
        assert_eq!(p.note_count("over_plan_limit"), 3, "{p:?}");
    }
    assert_eq!(active().await, most);
    assert_eq!(w.product("E").await.status, ProductStatus::Draft);
    assert_eq!(w.offer("E").await, ([("CZK".into(), 10_000)].into(), 5));
}

#[derive(Clone, Copy, PartialEq)]
enum At {
    Text,
    Cover,
}

async fn a_save_meets_a_picture(owner: PgPool, kind: &str, at: At) {
    let w = World::new(owner).await;
    w.put("/a.jpg", jpeg(1));
    let url = format!("{}/a.jpg", w.base);
    let old = Text {
        html: (at == At::Text).then(|| format!(r#"<p>Text<img src="{url}"></p>"#)),
        ..text("Starý název")
    };
    let image = (at == At::Cover).then(|| commerce::moving::record::Picture {
        url: url.clone(),
        alt: None,
    });
    let moved = match kind {
        "product" => {
            let mut r = product("1", "Starý název", vec![variant("A", "10", "1")]);
            if let Data::Product(p) = &mut r.data {
                p.texts = vec![old];
            }
            r
        }
        "category" => record(
            "1",
            Data::Category(commerce::moving::record::Category {
                parent: None,
                texts: vec![old],
                image,
                position: None,
                visibility: Visibility::Public,
            }),
        ),
        _ => record(
            "1",
            Data::Page(Page {
                kind: PageKind::BlogPost,
                texts: vec![old],
                published_at: None,
                image,
            }),
        ),
    };
    let id = w.staged("stary.example", &[moved]).await;
    w.write(id).await;
    let turn = || {
        let chain = (Uuid::now_v7(), 0);
        run::pictures_step(&w.db, &w.worker, w.shop.tenant, id, chain)
    };
    if at == At::Text {
        turn().await.unwrap();
        w.encode().await;
    }
    let entity: Uuid = sqlx::query_scalar("SELECT entity_id FROM move_pictures")
        .fetch_one(&mut *w.tx().await)
        .await
        .unwrap();

    let mut here = w.tx().await;
    match kind {
        "product" => {
            let now = products::get(&mut here, entity).await.unwrap();
            let mut input = products::product_input(&now);
            input.translations[0].name = "Náš název".into();
            products::replace(&mut here, ACTOR, entity, &input)
                .await
                .unwrap();
        }
        "category" => {
            let mut now = categories::get(&mut here, entity).await.unwrap();
            now.translations[0].name = "Náš název".into();
            let input = CategoryUpdate {
                image_asset_id: now.image_asset_id,
                size_guide_id: now.size_guide_id,
                translations: now.translations,
            };
            categories::update(&mut here, ACTOR, entity, &input)
                .await
                .unwrap();
        }
        _ => {
            let now = content::get(&mut here, entity).await.unwrap();
            let mut input = PageInput {
                kind: now.kind,
                legal_type: now.legal_type,
                status: now.status,
                published_at: now.published_at,
                image_asset_id: now.image_asset_id,
                translations: now.translations,
                still_covers_experiments: false,
            };
            input.translations[0].title = "Náš název".into();
            content::update(&mut here, ACTOR, entity, &input)
                .await
                .unwrap();
        }
    }
    let (turned, ()) = tokio::join!(turn(), async {
        w.somebody_waits_for_a_lock().await;
        here.commit().await.unwrap();
    });
    turned.unwrap();

    let mut tx = w.tx().await;
    let (name, html, cover) = match kind {
        "product" => {
            let now = products::get(&mut tx, entity).await.unwrap();
            let t = now.translations[0].clone();
            (t.name, t.description_html, None)
        }
        "category" => {
            let now = categories::get(&mut tx, entity).await.unwrap();
            let t = now.translations[0].clone();
            (t.name, t.description_html, now.image_asset_id)
        }
        _ => {
            let now = content::get(&mut tx, entity).await.unwrap();
            let t = now.translations[0].clone();
            let html = t.blocks.iter().find_map(|b| match b {
                Block::RichText { html } => Some(html.clone()),
                _ => None,
            });
            (t.title, html.unwrap_or_default(), now.image_asset_id)
        }
    };
    assert_eq!(name, "Náš název", "what was saved meanwhile stays");
    match at {
        At::Text => assert!(
            html.contains("src=\"/media/") && !html.contains(&url),
            "{html}"
        ),
        At::Cover => assert!(cover.is_some()),
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_product_saved_while_its_text_gets_a_picture_is_kept(owner: PgPool) {
    a_save_meets_a_picture(owner, "product", At::Text).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_category_saved_while_its_text_gets_a_picture_is_kept(owner: PgPool) {
    a_save_meets_a_picture(owner, "category", At::Text).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_post_saved_while_its_text_gets_a_picture_is_kept(owner: PgPool) {
    a_save_meets_a_picture(owner, "page", At::Text).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_category_saved_while_it_gets_its_cover_is_kept(owner: PgPool) {
    a_save_meets_a_picture(owner, "category", At::Cover).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_post_saved_while_it_gets_its_cover_is_kept(owner: PgPool) {
    a_save_meets_a_picture(owner, "page", At::Cover).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_menu_saved_while_the_run_writes_one_is_kept(owner: PgPool) {
    let w = World::new(owner).await;
    let items = vec![MenuItem {
        labels: BTreeMap::from([("cs".into(), "Ze starého".into())]),
        target: Target::Home,
        children: Vec::new(),
    }];
    let place = Place::Main;
    let id = w
        .staged(
            "stary.example",
            &[record("m", Data::Menu(Menu { place, items }))],
        )
        .await;
    let ours = MenuInput {
        items: vec![MenuEntry {
            label_i18n: BTreeMap::from([("cs".into(), "Naše".into())]),
            link: MenuLink::Url { url: "/".into() },
            children: Vec::new(),
        }],
    };
    let mut here = w.tx().await;
    menus::put(&mut here, ACTOR, "main", &ours).await.unwrap();
    let (done, ()) = tokio::join!(w.write(id), async {
        w.somebody_waits_for_a_lock().await;
        here.commit().await.unwrap();
    });
    let now = menus::entries(&mut w.tx().await, "main").await.unwrap();
    assert_eq!(now.unwrap()[0].label_i18n["cs"], "Naše");
    assert_eq!(part(&done.result, Part::Menus).note_count("menu_kept"), 1);
}
