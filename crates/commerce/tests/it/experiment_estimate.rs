use chrono::{DateTime, Utc};
use commerce::experiments::{self, Estimate};
use platform::db::tenant_tx;
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::experiment_readout::{buy, day, order};
use crate::experiments::published_cookie_page;

fn a_day_whose_last_80_days_have_event_partitions() -> DateTime<Utc> {
    Utc::now() + day(56.0)
}

async fn visitors_buy(
    runtime: &PgPool,
    shop: &Shop,
    order: Uuid,
    n: usize,
    at: DateTime<Utc>,
) -> Vec<String> {
    let anons: Vec<String> = (0..n)
        .map(|_| Uuid::now_v7().simple().to_string())
        .collect();
    buy(runtime, shop.tenant, &anons, at, order).await;
    anons
}

async fn estimate(runtime: &PgPool, shop: &Shop, now: DateTime<Utc>) -> Estimate {
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    experiments::estimate(&mut tx, now).await.unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_weeks_follow_the_buyers_of_the_last_56_days(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "est-weeks").await;
    let now = a_day_whose_last_80_days_have_event_partitions();
    assert_eq!(
        estimate(&runtime, &shop, now).await,
        Estimate {
            buyers: 0,
            days: 56,
            weeks: None,
            fits: false,
            cookie_page_ready: false,
        }
    );

    let paid = order(&runtime, &shop, "confirmed", "paid").await;
    visitors_buy(&runtime, &shop, paid, 1, now - day(57.0)).await;
    assert_eq!(estimate(&runtime, &shop, now).await.buyers, 0, "too old");
    let mut buyers = 0;
    for (n, weeks, fits) in [
        (28, 59, false),
        (228, 9, false),
        (229, 8, true),
        (799, 4, true),
        (800, 3, true),
        (1600, 3, true),
    ] {
        visitors_buy(&runtime, &shop, paid, n - buyers, now - day(1.0)).await;
        buyers = n;
        assert_eq!(
            estimate(&runtime, &shop, now).await,
            Estimate {
                buyers: n as u64,
                days: 56,
                weeks: Some(weeks),
                fits,
                cookie_page_ready: false,
            }
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_visitors_the_readout_would_count_are_buyers(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "est-buyers").await;
    let now = a_day_whose_last_80_days_have_event_partitions();
    let paid = order(&runtime, &shop, "confirmed", "paid").await;
    let cancelled = order(&runtime, &shop, "cancelled", "unpaid").await;
    let refunded = order(&runtime, &shop, "returned", "refunded").await;
    let again = visitors_buy(&runtime, &shop, paid, 3, now - day(5.0)).await;
    buy(&runtime, shop.tenant, &again, now - day(2.0), paid).await;
    visitors_buy(&runtime, &shop, cancelled, 10, now - day(2.0)).await;
    visitors_buy(&runtime, &shop, refunded, 10, now - day(2.0)).await;
    assert_eq!(estimate(&runtime, &shop, now).await.buyers, 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_young_shop_is_measured_from_its_first_purchase(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let now = a_day_whose_last_80_days_have_event_partitions();
    for (slug, age, days, weeks) in [
        ("est-day", 1.0, 14, 5),
        ("est-month", 28.5, 28, 9),
        ("est-old", 80.0, 56, 17),
    ] {
        let shop = testkit::storefront::shop(&runtime, slug).await;
        let paid = order(&runtime, &shop, "confirmed", "paid").await;
        visitors_buy(&runtime, &shop, paid, 1, now - day(age)).await;
        visitors_buy(&runtime, &shop, paid, 100, now - day(0.5)).await;
        let e = estimate(&runtime, &shop, now).await;
        assert_eq!((e.days, e.weeks), (days, Some(weeks)), "{slug}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_undone_order_before_the_opening_does_not_age_the_shop(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "est-undone").await;
    let now = a_day_whose_last_80_days_have_event_partitions();
    let cancelled = order(&runtime, &shop, "cancelled", "unpaid").await;
    let refunded = order(&runtime, &shop, "returned", "refunded").await;
    let paid = order(&runtime, &shop, "confirmed", "paid").await;
    visitors_buy(&runtime, &shop, cancelled, 1, now - day(50.0)).await;
    visitors_buy(&runtime, &shop, refunded, 1, now - day(40.0)).await;
    visitors_buy(&runtime, &shop, paid, 100, now - day(10.0)).await;
    let e = estimate(&runtime, &shop, now).await;
    assert_eq!((e.buyers, e.days, e.weeks), (100, 14, Some(5)));
}

#[sqlx::test(migrations = "../../migrations")]
async fn it_says_whether_the_cookie_page_lets_a_test_start(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "est-cookies").await;
    let now = a_day_whose_last_80_days_have_event_partitions();
    assert!(!estimate(&runtime, &shop, now).await.cookie_page_ready);
    published_cookie_page(&runtime, shop.tenant).await;
    assert!(estimate(&runtime, &shop, now).await.cookie_page_ready);
}
