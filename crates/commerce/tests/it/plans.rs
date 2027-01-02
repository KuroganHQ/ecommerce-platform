//! The newsletter allowance: the whole audience fits into the month or nothing is sent.

use chrono::{DateTime, Duration, Utc};
use commerce::marketing::campaigns::{
    self, Campaign, CampaignInput, CampaignStatus, EmailBlock, LocaleContent, RefusedCampaign,
};
use commerce::plans;
use platform::Error;
use platform::db::tenant_tx;
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::marketing::{subscribed, urls};

struct Ctx {
    runtime: PgPool,
    shop: Shop,
}

async fn setup(db: &PgPool) -> Ctx {
    plans::set_billing_on(true);
    let runtime = testkit::runtime_pool(db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "readers").await;
    testkit::on_trial(&runtime, shop.tenant).await;
    for name in ["anna", "bert", "cyril"] {
        subscribed(&runtime, &shop, &format!("{name}@example.com")).await;
    }
    Ctx { runtime, shop }
}

impl Ctx {
    async fn sent(&self, n: i32, template: &str, at: DateTime<Utc>) {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        sqlx::query(
            "INSERT INTO email_messages (tenant_id, stream, template, idempotency_key, to_email,
                                         locale, subject, created_at)
             SELECT $1, 'marketing', $2, 'old:' || $2 || gen_random_uuid(), 'x@example.com', 'cs',
                    'x', $3 FROM generate_series(1, $4)",
        )
        .bind(self.shop.tenant)
        .bind(template)
        .bind(at)
        .bind(n)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn campaign(&self) -> Uuid {
        let text = LocaleContent {
            subject: "Novinky".into(),
            preheader: String::new(),
            blocks: vec![EmailBlock::Heading { text: "x".into() }],
        };
        let input = CampaignInput {
            name: "Novinky".into(),
            segment_id: None,
            content: [("cs".to_owned(), text)].into(),
        };
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        let c = campaigns::create(&mut tx, "boss", &input).await.unwrap();
        tx.commit().await.unwrap();
        c.id
    }

    async fn schedule(&self, id: Uuid, at: Option<DateTime<Utc>>) -> Result<Campaign, Error> {
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        let c = campaigns::schedule(&mut tx, "boss", id, at, Utc::now()).await?;
        tx.commit().await.unwrap();
        Ok(c)
    }

    async fn run(&self, id: Uuid, at: DateTime<Utc>) -> Campaign {
        campaigns::run_batch(&self.runtime, &urls(), self.shop.tenant, id, at)
            .await
            .unwrap();
        let mut tx = tenant_tx(&self.runtime, self.shop.tenant).await.unwrap();
        campaigns::get(&mut tx, id).await.unwrap()
    }
}

fn numbers(e: Error) -> [Option<i64>; 3] {
    let Error::PlanLimit(r) = e else {
        panic!("{e:?}");
    };
    assert_eq!((r.what, r.plan), ("emails", Some("launch")));
    [r.used, r.allowed, r.needed]
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_newsletter_that_does_not_fit_is_refused_when_it_is_sent_off(db: PgPool) {
    let c = setup(&db).await;
    let now = Utc::now();
    c.sent(197, "campaign", now).await;
    let id = c.campaign().await;
    assert!(c.schedule(id, None).await.is_ok(), "exactly the rest");

    c.sent(1, "abandoned_cart", now).await;
    let refused = c.schedule(id, None).await.unwrap_err();
    assert_eq!(numbers(refused), [Some(198), Some(200), Some(3)]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_newsletters_and_flows_of_this_month_count(db: PgPool) {
    let c = setup(&db).await;
    let now = Utc::now();
    let last_month = plans::month_start(now) - Duration::seconds(1);
    c.sent(300, "campaign", last_month).await;
    c.sent(300, "order_confirmed", now).await;
    c.sent(300, "campaign_test", now).await;
    c.sent(50, "review_invite", now).await;
    c.sent(50, "watch_alert", now).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    assert_eq!(plans::usage(&mut tx).await.unwrap().emails, 100);
}

#[sqlx::test(migrations = "../../migrations")]
async fn when_its_time_comes_without_room_nothing_is_sent_and_both_numbers_stay(db: PgPool) {
    let c = setup(&db).await;
    let now = Utc::now();
    let id = c.campaign().await;
    c.schedule(id, None).await.unwrap();
    c.sent(199, "review_invite", now).await;
    let after = c.run(id, Utc::now()).await;
    assert_eq!(after.status, CampaignStatus::Draft);
    assert_eq!(after.refused, Some(RefusedCampaign { needs: 3, left: 1 }));
    assert_eq!(after.stats.recipients, 0, "nobody got it");

    testkit::subscribed(&c.runtime, c.shop.tenant, "launch").await;
    let again = c.schedule(id, None).await.unwrap();
    assert_eq!(again.refused, None);
    let after = c.run(id, Utc::now()).await;
    assert_eq!((after.status, after.stats.sent), (CampaignStatus::Sent, 3));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_campaign_on_its_way_keeps_its_place(db: PgPool) {
    let c = setup(&db).await;
    let first = c.campaign().await;
    c.schedule(first, None).await.unwrap();
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query("UPDATE campaigns SET status = 'sending', audience = 198 WHERE id = $1")
        .bind(first)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let second = c.campaign().await;
    let refused = c.schedule(second, None).await.unwrap_err();
    assert_eq!(numbers(refused), [Some(198), Some(200), Some(3)]);

    let after = c.run(first, Utc::now()).await;
    assert_eq!(after.stats.sent, 3, "a later batch is never refused");
    assert!(
        c.schedule(second, None).await.is_ok(),
        "the first one is over"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn next_month_has_its_own_allowance(db: PgPool) {
    let c = setup(&db).await;
    let now = Utc::now();
    c.sent(200, "campaign", now).await;
    let id = c.campaign().await;
    assert!(c.schedule(id, None).await.is_err());
    let later = plans::month_start(now + Duration::days(32)) + Duration::hours(9);
    assert!(c.schedule(id, Some(later)).await.is_ok());
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_closed_shop_sends_no_newsletter_and_says_so(db: PgPool) {
    let c = setup(&db).await;
    let now = Utc::now();
    let (waiting, half_sent) = (c.campaign().await, c.campaign().await);
    for id in [waiting, half_sent] {
        c.schedule(id, None).await.unwrap();
    }
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query("UPDATE campaigns SET status = 'sending', started_at = now() WHERE id = $1")
        .bind(half_sent)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    testkit::closed(&c.runtime, c.shop.tenant).await;
    let after = c.run(waiting, now).await;
    assert_eq!(after.status, CampaignStatus::Draft);
    assert!(after.stopped_by_closing && after.scheduled_at.is_none());
    let after = c.run(half_sent, now).await;
    assert_eq!(after.status, CampaignStatus::Cancelled);
    assert!(after.stopped_by_closing && after.finished_at.is_some());
    assert_eq!(after.stats.recipients, 0);
    let refused = c.schedule(waiting, None).await.unwrap_err();
    assert_eq!(refused.code(), "shop_closed");

    testkit::subscribed(&c.runtime, c.shop.tenant, "launch").await;
    assert!(!c.schedule(waiting, None).await.unwrap().stopped_by_closing);
    let after = c.run(waiting, Utc::now()).await;
    assert_eq!((after.status, after.stats.sent), (CampaignStatus::Sent, 3));
}
