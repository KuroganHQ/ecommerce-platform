//! Analytics (A20): counters without identifiers, consent-gated events, purchases, rollups,
//! dashboard numbers and tenant isolation.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, Duration, NaiveDate, Utc};
use commerce::analytics::{self, CounterBatch, DashboardQuery, PageCounter, SalesTotals};
use commerce::consent::{self, ConsentChoice, Purposes, Source, Subject, new_anon_id};
use commerce::invoicing::prague;
use platform::db::tenant_tx;
use serde_json::json;
use sqlx::PgPool;
use testkit::storefront::{Shop, raw_order, shop};
use uuid::Uuid;

async fn consent(runtime: &PgPool, shop: &Shop, subject: &str, analytics: bool) {
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    consent::record(
        &mut tx,
        &Subject::Anon(subject.into()),
        &ConsentChoice {
            purposes: Purposes {
                analytics: Some(analytics),
                ads: Some(false),
                ..Purposes::default()
            },
            text_version: "v1".into(),
            source: Source::Banner,
        },
        None,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

fn beacon(shop: &Shop) -> Vec<u8> {
    serde_json::to_vec(&json!({
        "events": [
            { "type": "page_view", "template": "product" },
            { "type": "view_item", "template": "product", "product_id": shop.product },
            { "type": "add_to_cart", "variant_id": shop.variants[0], "quantity": 2 },
            { "type": "web_vital", "template": "product", "name": "LCP", "value": 1800 },
            { "type": "web_vital", "template": "product", "name": "LCP", "value": 2600 },
            { "type": "search", "template": "search", "query": "Modré  TRIČKO" },
            { "type": "search", "template": "search", "query": "jan.novak@example.com" },
            { "type": "identify", "email": "a@b.cz" }
        ],
        // Claimed purposes are ignored (A20).
        "purposes": ["analytics"]
    }))
    .unwrap()
}

async fn ingest(
    runtime: &PgPool,
    shop: &Shop,
    subject: Option<&str>,
    at: chrono::DateTime<Utc>,
) -> usize {
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    let n = analytics::ingest(&mut tx, shop.cz, subject, &beacon(shop), at)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

async fn events(runtime: &PgPool, shop: &Shop) -> i64 {
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM events")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    n
}

#[sqlx::test(migrations = "../../migrations")]
async fn events_need_server_side_analytics_consent(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 2).await;
    let shop = shop(&runtime, "an").await;
    let now = Utc::now();
    let (yes, no, unknown) = (new_anon_id(), new_anon_id(), new_anon_id());
    consent(&runtime, &shop, &yes, true).await;
    consent(&runtime, &shop, &no, false).await;

    assert_eq!(ingest(&runtime, &shop, None, now).await, 0);
    assert_eq!(ingest(&runtime, &shop, Some(&no), now).await, 0);
    assert_eq!(ingest(&runtime, &shop, Some(&unknown), now).await, 0);
    assert_eq!(ingest(&runtime, &shop, Some("not-a-subject"), now).await, 0);
    assert_eq!(events(&runtime, &shop).await, 0, "nothing without consent");

    assert_eq!(ingest(&runtime, &shop, Some(&yes), now).await, 6);
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let rows: Vec<(String, String, Vec<String>)> =
        sqlx::query_as("SELECT DISTINCT anon_id, session_id::text, consent_purposes FROM events")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    let added: serde_json::Value =
        sqlx::query_scalar("SELECT props FROM events WHERE type = 'add_to_cart'")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        added["product_id"],
        json!(shop.product),
        "the product comes from the catalog"
    );
    assert_eq!(rows.len(), 1, "one visitor, one session");
    assert_ne!(rows[0].0, yes, "the consent subject is never stored");
    assert_eq!(rows[0].2, ["analytics"]);

    // A withdrawal stops collection at once.
    consent(&runtime, &shop, &yes, false).await;
    assert_eq!(ingest(&runtime, &shop, Some(&yes), now).await, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn sessions_split_after_thirty_idle_minutes(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 2).await;
    let shop = shop(&runtime, "an").await;
    let subject = new_anon_id();
    consent(&runtime, &shop, &subject, true).await;
    let t0 = Utc::now() - Duration::hours(2);
    ingest(&runtime, &shop, Some(&subject), t0).await;
    ingest(&runtime, &shop, Some(&subject), t0 + Duration::minutes(20)).await;
    ingest(&runtime, &shop, Some(&subject), t0 + Duration::minutes(55)).await;
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let sessions: i64 = sqlx::query_scalar("SELECT count(DISTINCT session_id) FROM events")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(sessions, 2);
    tx.commit().await.unwrap();

    // Out-of-order requests (the later timestamp wins the lock first) share one session.
    let other = new_anon_id();
    consent(&runtime, &shop, &other, true).await;
    ingest(&runtime, &shop, Some(&other), t0 + Duration::minutes(5)).await;
    ingest(&runtime, &shop, Some(&other), t0).await;
    // A session lasts at most a day, even without a 30-minute gap.
    let long = new_anon_id();
    consent(&runtime, &shop, &long, true).await;
    let start = Utc::now() - Duration::hours(26);
    for step in 0..78 {
        ingest(
            &runtime,
            &shop,
            Some(&long),
            start + Duration::minutes(20 * step),
        )
        .await;
    }
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let per_anon: i64 =
        sqlx::query_scalar("SELECT count(DISTINCT session_id) FROM events WHERE anon_id = $1")
            .bind(analytics::anon_id(shop.tenant, &other))
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(per_anon, 1);
    let long_sessions: i64 =
        sqlx::query_scalar("SELECT count(DISTINCT session_id) FROM events WHERE anon_id = $1")
            .bind(analytics::anon_id(shop.tenant, &long))
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert_eq!(
        long_sessions, 2,
        "26 hours of activity: a new session after a day"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn purchases_rollups_and_the_dashboard(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let shop = shop(&runtime, "an").await;
    let other = testkit::storefront::shop(&runtime, "other").await;
    let now = Utc::now();
    let today = prague::date(now);

    // Two consented visitors; one buys.
    let (buyer, browser) = (new_anon_id(), new_anon_id());
    for s in [&buyer, &browser] {
        consent(&runtime, &shop, s, true).await;
        ingest(&runtime, &shop, Some(s), now).await;
    }
    let paid = raw_order(&runtime, &shop, shop.cz, "CZK", 30_000, 2, "confirmed").await;
    raw_order(&runtime, &shop, shop.cz, "CZK", 10_000, 1, "pending").await;
    raw_order(&runtime, &shop, shop.cz, "CZK", 99_000, 9, "cancelled").await;
    raw_order(&runtime, &shop, shop.sk, "EUR", 1_000, 1, "confirmed").await;
    raw_order(&runtime, &other, other.cz, "CZK", 77_700, 7, "confirmed").await;

    let unconsented = new_anon_id();
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    // The purchase joins the consented buyer's session once; without a grant nothing is kept.
    assert!(
        analytics::link_purchase(&mut tx, paid, &buyer, now)
            .await
            .unwrap()
    );
    assert!(
        !analytics::link_purchase(&mut tx, paid, &buyer, now)
            .await
            .unwrap(),
        "a retried placement links nothing twice"
    );
    let other_order = raw_order(&runtime, &shop, shop.cz, "CZK", 5_000, 1, "confirmed").await;
    assert!(
        !analytics::link_purchase(&mut tx, other_order, &unconsented, now)
            .await
            .unwrap()
    );
    let purchases: i64 = sqlx::query_scalar("SELECT count(*) FROM events WHERE type = 'purchase'")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(purchases, 1);
    analytics::rollup(&mut tx, today).await.unwrap();
    analytics::rollup(&mut tx, today).await.unwrap(); // idempotent
    tx.commit().await.unwrap();

    let batch = CounterBatch {
        batch_id: uuid::Uuid::now_v7(),
        counters: vec![
            PageCounter {
                tenant_id: shop.tenant,
                market_id: shop.cz,
                day: today,
                template: "product".into(),
                requests: 40,
            },
            PageCounter {
                tenant_id: shop.tenant,
                market_id: shop.cz,
                day: today,
                template: "home".into(),
                requests: 60,
            },
            // Another tenant's market under this tenant: skipped, not an error.
            PageCounter {
                tenant_id: shop.tenant,
                market_id: other.cz,
                day: today,
                template: "home".into(),
                requests: 1_000,
            },
        ],
    };
    let first = analytics::record_counters(&runtime, &batch).await.unwrap();
    assert_eq!((first.counters, first.replayed_tenants), (2, 0));
    // The edge resends a batch whose answer it lost: not counted twice.
    let again = analytics::record_counters(&runtime, &batch).await.unwrap();
    assert_eq!((again.counters, again.replayed_tenants), (0, 1));

    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    sqlx::query(
        "WITH a AS (INSERT INTO assets (tenant_id, key, status, variants)
             VALUES ($1, 'original', 'ready', $3) RETURNING id)
         INSERT INTO product_media (tenant_id, product_id, asset_id, position)
         SELECT $1, $2, id, 0 FROM a",
    )
    .bind(shop.tenant)
    .bind(shop.product)
    .bind(json!([
        { "key": "tee-640.webp", "width": 640, "height": 640, "format": "webp", "bytes": 1 },
        { "key": "tee-160.webp", "width": 160, "height": 160, "format": "webp", "bytes": 1 },
    ]))
    .execute(&mut *tx)
    .await
    .unwrap();
    let d = analytics::dashboard(
        &mut tx,
        &DashboardQuery {
            from: today - chrono::Days::new(6),
            to: today,
            market_id: Some(shop.cz),
        },
    )
    .await
    .unwrap();
    assert_eq!(d.sales.len(), 1);
    assert_eq!(
        (
            d.sales[0].currency.as_str(),
            d.sales[0].revenue_minor,
            d.sales[0].orders,
            d.sales[0].aov_minor
        ),
        ("CZK", 45_000, 3, 15_000)
    );
    assert_eq!(d.daily_traffic.len(), 7);
    assert_eq!(d.traffic.page_requests, 100);
    assert_eq!(d.traffic.consented_sessions, 2);
    assert_eq!(d.traffic.consented_page_views, 2);
    assert_eq!(d.traffic.conversion_rate, Some(0.5));
    let funnel: Vec<i64> = d.traffic.funnel.iter().map(|s| s.sessions).collect();
    assert_eq!(funnel, [2, 2, 2, 0, 1]);
    assert_eq!(d.top_products[0].units, 4);
    assert_eq!(d.top_products[0].image.as_deref(), Some("tee-160.webp"));
    assert_eq!(
        d.top_searches.len(),
        1,
        "contact-like queries are not stored"
    );
    assert_eq!(
        (d.top_searches[0].query.as_str(), d.top_searches[0].count),
        ("modre tricko", 2)
    );
    let lcp = &d.web_vitals[0];
    assert_eq!(
        (lcp.template.as_str(), lcp.metric.as_str(), lcp.samples),
        ("product", "LCP", 4)
    );
    assert!((lcp.p75 - 2600.0).abs() < 1e-9, "{}", lcp.p75);

    // All markets: two currencies.
    let all = analytics::dashboard(
        &mut tx,
        &DashboardQuery {
            from: today,
            to: today,
            market_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(all.sales.len(), 2);
    assert!(
        analytics::dashboard(
            &mut tx,
            &DashboardQuery {
                from: today,
                to: today,
                market_id: Some(other.cz),
            },
        )
        .await
        .is_err(),
        "another tenant's market"
    );
    tx.commit().await.unwrap();

    // The other tenant sees none of it.
    let mut tx = tenant_tx(&runtime, other.tenant).await.unwrap();
    for table in [
        "events",
        "daily_metrics",
        "analytics_counters",
        "analytics_counter_batches",
    ] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        assert_eq!(n, 0, "{table}");
    }
    let o = analytics::dashboard(
        &mut tx,
        &DashboardQuery {
            from: today,
            to: today,
            market_id: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(o.sales[0].revenue_minor, 77_700);
    let written = sqlx::query(
        "INSERT INTO events (id, tenant_id, at, type) VALUES (gen_random_uuid(), $1, now(), 'page_view')",
    )
    .bind(shop.tenant)
    .execute(&mut *tx)
    .await;
    assert!(written.is_err(), "RLS refuses writes for another tenant");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_visit_at_half_past_midnight_belongs_to_the_new_day(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let shop = shop(&runtime, "an").await;
    let (late, early, day): (DateTime<Utc>, DateTime<Utc>, NaiveDate) = sqlx::query_as(
        "SELECT (d - interval '30 minutes') AT TIME ZONE 'Europe/Prague',
                (d + interval '30 minutes') AT TIME ZONE 'Europe/Prague', d::date
         FROM date_trunc('day', now() AT TIME ZONE 'Europe/Prague' - interval '2 days') d",
    )
    .fetch_one(&runtime)
    .await
    .unwrap();
    for at in [late, early, early] {
        let visitor = new_anon_id();
        consent(&runtime, &shop, &visitor, true).await;
        ingest(&runtime, &shop, Some(&visitor), at).await;
    }

    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    for (day, visits) in [(day - chrono::Days::new(1), 1), (day, 2)] {
        analytics::rollup(&mut tx, day).await.unwrap();
        let query = DashboardQuery {
            from: day,
            to: day,
            market_id: None,
        };
        let d = analytics::dashboard(&mut tx, &query).await.unwrap();
        assert_eq!(d.traffic.consented_sessions, visits, "{day}");
        assert_eq!(d.traffic.consented_page_views, visits, "{day}");
        assert_eq!(d.top_searches[0].count, visits, "{day}");
        assert_eq!(d.web_vitals[0].samples, 2 * visits, "{day}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn best_sellers_are_ranked_within_each_currency(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let shop = shop(&runtime, "best").await;
    let sell = async |market, currency: &str, name: String, units: i32| {
        let order = raw_order(&runtime, &shop, market, currency, 1_000, units, "confirmed").await;
        let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
        sqlx::query("UPDATE order_lines SET product_id = NULL, name = $2 WHERE order_id = $1")
            .bind(order)
            .bind(name)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    };
    for units in 10..=21 {
        sell(shop.cz, "CZK", format!("cz-{units}"), units).await;
    }
    sell(shop.sk, "EUR", "sk-1".into(), 1).await;
    sell(shop.sk, "EUR", "sk-2".into(), 2).await;

    let today = prague::date(Utc::now());
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let query = DashboardQuery {
        from: today,
        to: today,
        market_id: None,
    };
    let d = analytics::dashboard(&mut tx, &query).await.unwrap();
    let best = |currency: &str| -> Vec<&str> {
        d.top_products
            .iter()
            .filter(|p| p.currency == currency)
            .map(|p| p.name.as_str())
            .collect()
    };
    assert_eq!(best("EUR"), ["sk-2", "sk-1"]);
    assert_eq!(
        best("CZK"),
        [
            "cz-21", "cz-20", "cz-19", "cz-18", "cz-17", "cz-16", "cz-15", "cz-14", "cz-13",
            "cz-12"
        ],
        "at most ten of a currency"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_rollups_of_one_tenant_wait_for_each_other(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let shop = shop(&runtime, "lock").await;
    let day = prague::date(Utc::now()) - chrono::Days::new(1);
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    sqlx::query(
        "INSERT INTO events (id, tenant_id, at, type, market_id)
         SELECT gen_random_uuid(), $1, $2 + time '12:00', 'page_view', $3
         FROM generate_series(1, 3)",
    )
    .bind(shop.tenant)
    .bind(day)
    .bind(shop.cz)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mut first = tenant_tx(&runtime, shop.tenant).await.unwrap();
    analytics::rollup(&mut first, day).await.unwrap();
    let second = tokio::spawn({
        let (runtime, tenant) = (runtime.clone(), shop.tenant);
        async move {
            let mut tx = tenant_tx(&runtime, tenant).await.unwrap();
            analytics::rollup(&mut tx, day).await.unwrap();
            tx.commit().await.unwrap();
        }
    });
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    first.commit().await.unwrap();
    second.await.unwrap();

    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let views: f64 = sqlx::query_scalar(
        "SELECT sum(value) FROM daily_metrics WHERE date = $1 AND metric = 'page_views'",
    )
    .bind(day)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!(views, 3.0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn partitions_are_created_ahead_and_dropped_after_retention(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 1).await;
    let created: i32 = sqlx::query_scalar("SELECT platform.ensure_event_partitions(3)")
        .fetch_one(&runtime)
        .await
        .unwrap();
    assert_eq!(created, 1, "one more month ahead");
    // Keep 0 months: every partition that ended before now goes (last month's).
    let dropped: i32 = sqlx::query_scalar("SELECT platform.drop_event_partitions(0)")
        .fetch_one(&runtime)
        .await
        .unwrap();
    assert_eq!(dropped, 1);
    let dropped: i32 = sqlx::query_scalar("SELECT platform.drop_event_partitions(13)")
        .fetch_one(&runtime)
        .await
        .unwrap();
    assert_eq!(dropped, 0);
    // The runtime role cannot read a partition directly.
    let direct = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT 1 FROM events_{}",
        Utc::now().format("%Y_%m")
    )))
    .fetch_all(&runtime)
    .await;
    assert!(direct.is_err());
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_dashboard_carries_the_period_before_by_the_same_rules(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let shop = shop(&runtime, "an").await;
    let today = prague::date(Utc::now());
    let ago = |days: u64| today - chrono::Days::new(days);

    for (market, currency, total, status, days) in [
        (shop.cz, "CZK", 30_000, "confirmed", 0),
        (shop.cz, "CZK", 20_000, "confirmed", 6),
        (shop.cz, "CZK", 10_000, "confirmed", 7),
        (shop.cz, "CZK", 30_000, "delivered", 13),
        (shop.cz, "CZK", 99_000, "cancelled", 8),
        (shop.sk, "EUR", 1_000, "confirmed", 8),
        (shop.cz, "CZK", 77_000, "confirmed", 14),
    ] {
        let order = raw_order(&runtime, &shop, market, currency, total, 1, status).await;
        let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
        sqlx::query("UPDATE orders SET placed_at = $2 WHERE id = $1")
            .bind(order)
            .bind(ago(days).and_hms_opt(0, 0, 0).unwrap().and_utc())
            .execute(&mut *tx)
            .await
            .unwrap();
        for (metric, value) in [("sessions", 10.0), ("funnel.purchase", 1.0)] {
            sqlx::query(
                "INSERT INTO daily_metrics (tenant_id, date, market_id, metric, dims, value)
                 VALUES ($1, $2, $3, $4, '{}', $5) ON CONFLICT DO NOTHING",
            )
            .bind(shop.tenant)
            .bind(ago(days))
            .bind(market)
            .bind(metric)
            .bind(value)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        sqlx::query(
            "INSERT INTO analytics_counters (tenant_id, market_id, day, template, requests)
             VALUES ($1, $2, $3, 'home', 100) ON CONFLICT DO NOTHING",
        )
        .bind(shop.tenant)
        .bind(market)
        .bind(ago(days))
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let mut ask = async |from, to, market_id| {
        analytics::dashboard(
            &mut tx,
            &DashboardQuery {
                from,
                to,
                market_id,
            },
        )
        .await
        .unwrap()
    };
    for market in [None, Some(shop.cz)] {
        let week = ask(ago(6), today, market).await;
        let before = ask(ago(13), ago(7), market).await;
        assert_eq!((week.previous.from, week.previous.to), (ago(13), ago(7)));
        assert_eq!(week.sales[0].revenue_minor, 50_000);
        let czk = &week.previous.sales[0];
        assert_eq!(
            (czk.revenue_minor, czk.orders, czk.aov_minor),
            (40_000, 2, 20_000)
        );
        assert_eq!(
            json!(week.previous.sales),
            json!(before.sales),
            "the period before shows what a report of that period shows"
        );
        assert_eq!(week.previous.page_requests, before.traffic.page_requests);
        assert_eq!(
            week.previous.consented_sessions,
            before.traffic.consented_sessions
        );
        assert!(week.previous.consented_sessions > 0);
        assert_eq!(
            week.previous.conversion_rate,
            before.traffic.conversion_rate
        );
    }

    let empty = ask(ago(30), ago(20), None).await.previous;
    assert_eq!((empty.from, empty.to), (ago(41), ago(31)));
    assert!(empty.sales.is_empty());
    assert_eq!((empty.page_requests, empty.consented_sessions), (0, 0));
    assert_eq!(empty.conversion_rate, None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_fully_refunded_short_paid_order_brought_nothing_in_either_period(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let shop = shop(&runtime, "an").await;
    let today = prague::date(Utc::now());
    let ago = |days: u64| today - chrono::Days::new(days);

    for days in [0, 7] {
        let kept = raw_order(&runtime, &shop, shop.cz, "CZK", 5_000, 1, "delivered").await;
        let order = raw_order(&runtime, &shop, shop.cz, "CZK", 10_000, 1, "delivered").await;
        let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
        let attempt: Uuid = sqlx::query_scalar(
            "INSERT INTO payment_attempts (tenant_id, order_id, method, status, amount_minor, currency)
             VALUES ($1, $2, 'fake', 'succeeded', 9000, 'CZK') RETURNING id",
        )
        .bind(shop.tenant)
        .bind(order)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO refunds (tenant_id, order_id, attempt_id, amount_minor, currency, status, created_by)
             VALUES ($1, $2, $3, 9000, 'CZK', 'succeeded', 'test')",
        )
        .bind(shop.tenant)
        .bind(order)
        .bind(attempt)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE orders SET payment_status = 'refunded', paid_attempt_id = $2 WHERE id = $1",
        )
        .bind(order)
        .bind(attempt)
        .execute(&mut *tx)
        .await
        .unwrap();
        sqlx::query("UPDATE orders SET placed_at = $1 WHERE id = ANY($2)")
            .bind(ago(days).and_hms_opt(0, 0, 0).unwrap().and_utc())
            .bind([kept, order])
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let week = analytics::dashboard(
        &mut tx,
        &DashboardQuery {
            from: ago(6),
            to: today,
            market_id: None,
        },
    )
    .await
    .unwrap();
    let money = |sales: &[SalesTotals]| (sales[0].revenue_minor, sales[0].orders);
    assert_eq!(money(&week.sales), (5_000, 2), "this period");
    assert_eq!(money(&week.previous.sales), (5_000, 2), "the period before");
    assert_eq!(week.daily_sales[0].revenue_minor, 5_000, "by day");
}

struct StatementCounter(Arc<AtomicUsize>);

impl tracing::Subscriber for StatementCounter {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == "sqlx::query"
    }
    fn event(&self, _: &tracing::Event<'_>) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_full_beacon_costs_as_many_statements_as_one_event(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 1).await;
    let shop = shop(&runtime, "an").await;
    let subject = new_anon_id();
    consent(&runtime, &shop, &subject, true).await;
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let mut statements = async |events: usize| {
        let add = |i: usize| json!({ "type": "add_to_cart", "variant_id": shop.variants[i % shop.variants.len()] });
        let body = json!({ "events": (0..events).map(add).collect::<Vec<_>>() }).to_string();
        let count = Arc::new(AtomicUsize::new(0));
        let counting = tracing::subscriber::set_default(StatementCounter(count.clone()));
        let stored = analytics::ingest(
            &mut tx,
            shop.cz,
            Some(&subject),
            body.as_bytes(),
            Utc::now(),
        )
        .await
        .unwrap();
        drop(counting);
        assert_eq!(stored, events);
        count.load(Ordering::Relaxed)
    };
    let one = statements(1).await;
    assert!(one > 0, "statements are counted");
    assert_eq!(statements(50).await, one);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_beacon_keeps_its_valid_events_in_order_each_time_it_is_sent(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 2).await;
    let shop = shop(&runtime, "an").await;
    let other = testkit::storefront::shop(&runtime, "other").await;
    let subject = new_anon_id();
    consent(&runtime, &shop, &subject, true).await;
    let (v0, v1, unknown) = (shop.variants[0], shop.variants[1], Uuid::now_v7());
    let claimed = Uuid::now_v7();
    let body = json!({ "events": [
        { "type": "add_to_cart", "variant_id": v0, "quantity": 2 },
        { "type": "login" },
        { "type": "add_to_cart", "variant_id": unknown },
        { "type": "page_view", "template": "home", "email": "a@b.cz" },
        { "type": "add_to_cart", "variant_id": other.variants[0] },
        "page_view",
        { "type": "add_to_cart", "variant_id": v0 },
        { "type": "add_to_cart", "variant_id": v1, "product_id": claimed },
    ] })
    .to_string();
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let now = Utc::now();
    for _ in 0..2 {
        let stored = analytics::ingest(&mut tx, shop.cz, Some(&subject), body.as_bytes(), now)
            .await
            .unwrap();
        assert_eq!(stored, 6);
    }
    let rows: Vec<(serde_json::Value, Uuid, DateTime<Utc>)> =
        sqlx::query_as("SELECT props, market_id, at FROM events ORDER BY id")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    let add = |product: Option<Uuid>, variant: Uuid, quantity: i64| {
        json!({ "template": "other", "product_id": product, "variant_id": variant,
                "quantity": quantity })
    };
    let once = [
        add(Some(shop.product), v0, 2),
        add(None, unknown, 1),
        json!({ "template": "home" }),
        add(None, other.variants[0], 1),
        add(Some(shop.product), v0, 1),
        add(Some(claimed), v1, 1),
    ];
    let props: Vec<_> = rows.iter().map(|r| r.0.clone()).collect();
    assert_eq!(props, [once.clone(), once].concat());
    assert!(rows.iter().all(|r| r.1 == shop.cz));
    assert!(
        rows.iter()
            .all(|r| r.2.timestamp_micros() == now.timestamp_micros())
    );
    let sessions: i64 = sqlx::query_scalar("SELECT count(DISTINCT session_id) FROM events")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(sessions, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn sales_and_traffic_add_up_by_prague_day_and_currency(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 3).await;
    let shop = shop(&runtime, "an").await;
    let day = |d| NaiveDate::from_ymd_opt(2026, 3, d).unwrap();
    let mut orders = vec![];
    for (market, currency, total, status, at) in [
        (
            shop.cz,
            "CZK",
            70_000,
            "confirmed",
            "2026-03-27T22:59:59.999999Z",
        ),
        (shop.cz, "CZK", 10_000, "confirmed", "2026-03-27T23:00:00Z"),
        (
            shop.cz,
            "CZK",
            5_001,
            "delivered",
            "2026-03-28T22:59:59.999999Z",
        ),
        (shop.sk, "EUR", 1_000, "confirmed", "2026-03-28T12:00:00Z"),
        (shop.cz, "CZK", 99_000, "cancelled", "2026-03-28T12:00:00Z"),
        (shop.cz, "CZK", 20_000, "delivered", "2026-03-29T22:00:00Z"),
        (shop.cz, "CZK", 8_000, "returned", "2026-03-30T01:30:00Z"),
        (shop.sk, "EUR", 2_001, "confirmed", "2026-03-31T21:30:00Z"),
        (shop.cz, "CZK", 60_000, "confirmed", "2026-03-31T22:00:00Z"),
    ] {
        let order = raw_order(&runtime, &shop, market, currency, total, 1, status).await;
        let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
        let attempt: Uuid = sqlx::query_scalar(
            "INSERT INTO payment_attempts (tenant_id, order_id, method, status, amount_minor, currency)
             VALUES ($1, $2, 'fake', 'succeeded', $3, $4) RETURNING id",
        )
        .bind(shop.tenant)
        .bind(order)
        .bind(total)
        .bind(currency)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE orders SET placed_at = $2::timestamptz, paid_attempt_id = $3 WHERE id = $1",
        )
        .bind(order)
        .bind(at.parse::<DateTime<Utc>>().unwrap())
        .bind(attempt)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        orders.push((order, attempt));
    }

    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    let (edited, old_attempt) = orders[5];
    let edit = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO order_edits (id, tenant_id, order_id, before, after, actor, paid_attempt_id)
         VALUES ($1, $2, $3, '{}', '{}', 'test', $4)",
    )
    .bind(edit)
    .bind(shop.tenant)
    .bind(edited)
    .bind(old_attempt)
    .execute(&mut *tx)
    .await
    .unwrap();
    let new_attempt: Uuid = sqlx::query_scalar(
        "INSERT INTO payment_attempts (tenant_id, order_id, method, status, amount_minor, currency)
         VALUES ($1, $2, 'fake', 'succeeded', 20000, 'CZK') RETURNING id",
    )
    .bind(shop.tenant)
    .bind(edited)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE orders SET paid_attempt_id = $2 WHERE id = $1")
        .bind(edited)
        .bind(new_attempt)
        .execute(&mut *tx)
        .await
        .unwrap();
    for ((order, attempt), amount, status, edit_id) in [
        (orders[1], 3_000, "succeeded", None),
        (orders[1], 500, "failed", None),
        (orders[1], 700, "pending", None),
        ((edited, old_attempt), 4_000, "succeeded", None),
        ((edited, new_attempt), 1_000, "succeeded", None),
        ((edited, new_attempt), 6_000, "succeeded", Some(edit)),
        (orders[6], 7_500, "succeeded", None),
    ] {
        sqlx::query(
            "INSERT INTO refunds (tenant_id, order_id, attempt_id, amount_minor, currency, status,
                                  created_by, edit_id)
             VALUES ($1, $2, $3, $4, 'CZK', $5, 'test', $6)",
        )
        .bind(shop.tenant)
        .bind(order)
        .bind(attempt)
        .bind(amount)
        .bind(status)
        .bind(edit_id)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    sqlx::query("UPDATE orders SET payment_status = 'refunded' WHERE id = $1")
        .bind(orders[6].0)
        .execute(&mut *tx)
        .await
        .unwrap();
    for (market, d, metric, dims, value) in [
        (shop.cz, 28, "sessions", json!({}), 5.0),
        (shop.sk, 28, "sessions", json!({}), 2.0),
        (shop.cz, 28, "page_views", json!({}), 50.0),
        (
            shop.cz,
            28,
            "product.views",
            json!({ "product_id": shop.product }),
            90.0,
        ),
        (shop.sk, 31, "sessions", json!({}), 3.0),
        (shop.cz, 27, "sessions", json!({}), 70.0),
    ] {
        sqlx::query(
            "INSERT INTO daily_metrics (tenant_id, date, market_id, metric, dims, value)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(shop.tenant)
        .bind(day(d))
        .bind(market)
        .bind(metric)
        .bind(dims)
        .bind(value)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    for (market, d, template, requests) in [
        (shop.cz, 28, "home", 100_i64),
        (shop.cz, 28, "product", 40),
        (shop.sk, 28, "home", 7),
        (shop.cz, 30, "home", 9),
        (shop.cz, 27, "home", 800),
    ] {
        sqlx::query(
            "INSERT INTO analytics_counters (tenant_id, market_id, day, template, requests)
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(shop.tenant)
        .bind(market)
        .bind(day(d))
        .bind(template)
        .bind(requests)
        .execute(&mut *tx)
        .await
        .unwrap();
    }

    let sale = |date: &str, currency: &str, revenue: i64, orders: i64| json!({ "date": date, "currency": currency, "revenue_minor": revenue, "orders": orders });
    let total = |currency: &str, revenue: i64, orders: i64, aov: i64| {
        json!({ "currency": currency, "revenue_minor": revenue, "orders": orders,
                "aov_minor": aov })
    };
    let traffic = |date: &str, requests: i64, sessions: i64| json!({ "date": date, "page_requests": requests, "consented_sessions": sessions });
    let czk = total("CZK", 27_001, 4, 6_750);
    let czk_days = [
        sale("2026-03-28", "CZK", 12_001, 2),
        sale("2026-03-30", "CZK", 15_000, 2),
    ];
    for zone in ["UTC", "America/Los_Angeles", "Europe/Prague"] {
        sqlx::query("SELECT set_config('TimeZone', $1, true)")
            .bind(zone)
            .execute(&mut *tx)
            .await
            .unwrap();
        let mut ask = async |market_id| {
            let query = DashboardQuery {
                from: day(28),
                to: day(31),
                market_id,
            };
            analytics::dashboard(&mut tx, &query).await.unwrap()
        };
        let all = ask(None).await;
        assert_eq!(
            json!(all.sales),
            json!([czk, total("EUR", 3_001, 2, 1_501)]),
            "{zone}"
        );
        assert_eq!(
            json!(all.daily_sales),
            json!([
                czk_days[0],
                sale("2026-03-28", "EUR", 1_000, 1),
                czk_days[1],
                sale("2026-03-31", "EUR", 2_001, 1),
            ]),
            "{zone}"
        );
        assert_eq!(
            json!(all.daily_traffic),
            json!([
                traffic("2026-03-28", 147, 7),
                traffic("2026-03-29", 0, 0),
                traffic("2026-03-30", 9, 0),
                traffic("2026-03-31", 0, 3),
            ]),
            "{zone}"
        );
        let cz = ask(Some(shop.cz)).await;
        assert_eq!(json!(cz.sales), json!([czk]), "{zone}");
        assert_eq!(json!(cz.daily_sales), json!(czk_days), "{zone}");
        assert_eq!(
            json!(cz.daily_traffic),
            json!([
                traffic("2026-03-28", 140, 5),
                traffic("2026-03-29", 0, 0),
                traffic("2026-03-30", 9, 0),
                traffic("2026-03-31", 0, 0),
            ]),
            "{zone}"
        );
    }
}
