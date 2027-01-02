//! A move through the real worker: its jobs wait in queues of their own, and what it writes is
//! news for nobody outside the shop.

use std::time::Duration;

use axum::Router;
use axum::routing::get;
use commerce::ai::settings::{self, AiSettingsChange};
use commerce::moving::reader::Platform;
use commerce::moving::run::{self, FileCheck, MoveStatus, NewFile, NewMove, Parts};
use commerce::moving::source::Way;
use commerce::webhooks::{self, NewSubscription, Webhooks};
use object_store::ObjectStoreExt;
use object_store::path::Path;
use platform::crypto::SecretBox;
use platform::db::tenant_tx;
use platform::http::SafeClient;
use sqlx::PgPool;
use tokio::sync::watch;
use worker::handlers::{self, Extra};
use worker::outbox;
use worker::runner::{self, RunnerConfig};

const ACTOR: &str = "owner";

/// Kinds and queues of the tenant's jobs.
async fn jobs(owner: &PgPool) -> Vec<(String, String)> {
    sqlx::query_as("SELECT DISTINCT kind, queue FROM queue.jobs ORDER BY kind, queue")
        .fetch_all(owner)
        .await
        .unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_move_reaches_no_webhook_flow_or_ai_job(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 12).await;
    let shop = testkit::storefront::shop(&runtime, "tichy").await;
    let storage = testkit::memory_storage();
    let mut jpeg = std::io::Cursor::new(Vec::new());
    image::RgbImage::from_pixel(32, 32, image::Rgb([9, 90, 200]))
        .write_to(&mut jpeg, image::ImageFormat::Jpeg)
        .unwrap();
    let jpeg = jpeg.into_inner();
    let app = Router::new().route("/hrnek.jpg", get(move || async move { jpeg }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://localhost:{}", listener.local_addr().unwrap().port());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let hooks = Webhooks {
        secrets: SecretBox::new(&[7; 32]),
        http: SafeClient::new(["localhost".to_owned()]).unwrap(),
        require_https: false,
    };

    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let everything = NewSubscription {
        url: format!("{base}/hook"),
        events: webhooks::EVENTS.iter().map(|e| (*e).to_owned()).collect(),
        description: "ERP".into(),
        active: true,
    };
    webhooks::create(&mut tx, &hooks, ACTOR, &everything)
        .await
        .unwrap();
    commerce::flows::ensure_defaults(&mut tx).await.unwrap();
    sqlx::query("UPDATE flow_definitions SET enabled = true")
        .execute(&mut *tx)
        .await
        .unwrap();
    let on = AiSettingsChange {
        alt_texts: Some(true),
        review_summaries: Some(true),
        insights: None,
    };
    settings::put(&mut tx, ACTOR, &on).await.unwrap();
    let new = NewMove {
        platform: Platform::Shoptet,
        way: Way::Files,
        address: "stary.example".into(),
        market_id: shop.cz,
    };
    let id = run::create(&mut tx, ACTOR, &new).await.unwrap().id;
    let csv = format!(
        "code;name;price;currency;stock;image;categoryText\n\
         H-1;Hrnek;290;CZK;5;{base}/hrnek.jpg;Hrnky\n"
    );
    let file = NewFile {
        name: "produkty.csv".into(),
        size: csv.len() as u64,
    };
    run::upload(&mut tx, &storage, id, "products", &file)
        .await
        .unwrap();
    let key = Path::from(format!("move-uploads/{}/{id}/products", shop.tenant));
    storage.private.put(&key, csv.into()).await.unwrap();
    run::check(&mut tx, &storage, id, "products", &FileCheck::default())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    sqlx::query("DELETE FROM queue.jobs")
        .execute(&db)
        .await
        .unwrap();

    let extra = Extra {
        fetch: hooks.http.clone(),
        webhooks: Some(hooks.clone()),
        ..Extra::disabled().unwrap()
    };
    let handlers = handlers::all(storage, testkit::dead_meili(), None, None, extra);
    let mut cfg = RunnerConfig::new("test".into(), 2);
    cfg.poll_interval = Duration::from_millis(20);
    let (stop, shutdown) = watch::channel(false);
    let worker = tokio::spawn(runner::run_background_jobs(
        runtime.clone(),
        handlers,
        cfg,
        shutdown,
    ));
    let reach = async |wanted: MoveStatus| {
        for _ in 0..500 {
            let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
            let m = run::get(&mut tx, id).await.unwrap();
            if m.status == wanted {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the move never becomes {wanted:?}: {:?}", jobs(&db).await);
    };
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    run::read(&mut tx, ACTOR, id, &Parts::default())
        .await
        .unwrap();
    tx.commit().await.unwrap();
    reach(MoveStatus::Ready).await;
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    run::write(&mut tx, ACTOR, id).await.unwrap();
    tx.commit().await.unwrap();
    reach(MoveStatus::Done).await;
    for _ in 0..500 {
        let ready: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM queue.outbox WHERE type = 'asset.ready' AND origin = 'move'",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        if ready > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    stop.send(true).unwrap();
    worker.await.unwrap();

    let told: Vec<(String, bool)> = sqlx::query_as(
        "SELECT DISTINCT type, origin IS NOT DISTINCT FROM 'move' FROM queue.outbox
         WHERE dispatched_at IS NULL ORDER BY type",
    )
    .fetch_all(&db)
    .await
    .unwrap();
    for expected in [
        "asset.ready",
        "inventory.changed",
        "price.changed",
        "product.created",
    ] {
        assert!(
            told.contains(&(expected.into(), true)),
            "{expected}: {told:?}"
        );
    }
    assert!(told.iter().all(|(_, moved)| *moved), "{told:?}");
    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    for (kind, queue) in jobs(&db).await {
        let allowed = match kind.as_str() {
            "moving.step" | "moving.pictures" | "search.index_product" | "edge.purge" => "moving",
            "media.process" => "moving_media",
            "feeds.export" | "privacy.delete_objects" => "default",
            _ => panic!("a move must not cause {kind}"),
        };
        assert_eq!(queue, allowed, "{kind}");
    }
    let sent: i64 = sqlx::query_scalar("SELECT count(*) FROM webhook_deliveries")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(sent, 0);

    // The same shop, the same product, a person's edit: everybody hears of it.
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let product: uuid::Uuid =
        sqlx::query_scalar("SELECT product_id FROM variants WHERE sku = 'H-1'")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    let before = commerce::catalog::products::get(&mut tx, product)
        .await
        .unwrap();
    assert_eq!(before.media.len(), 1);
    let input = commerce::catalog::products::product_input(&before);
    commerce::catalog::products::replace(&mut tx, ACTOR, product, &input)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    while outbox::dispatch_batch(&runtime).await.unwrap() > 0 {}
    let kinds: Vec<String> = jobs(&db).await.into_iter().map(|(kind, _)| kind).collect();
    for expected in [handlers::FANOUT_JOB, commerce::ai::alt_text::JOB] {
        assert!(kinds.iter().any(|k| k == expected), "{expected}: {kinds:?}");
    }
}
