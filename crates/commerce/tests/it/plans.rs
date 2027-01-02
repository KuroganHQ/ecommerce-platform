//! The newsletter allowance: the whole audience fits into the month or nothing is sent.

use chrono::{DateTime, Duration, Utc};
use commerce::catalog::categories;
use commerce::catalog::products::{self, ProductStatus};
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
    assert_eq!((&*r.what, r.plan.as_deref()), ("emails", Some("launch")));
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
async fn only_mail_to_the_counted_audience_frees_its_place(db: PgPool) {
    let c = setup(&db).await;
    let first = c.campaign().await;
    c.schedule(first, None).await.unwrap();
    let late = subscribed(&c.runtime, &c.shop, "late@example.com").await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query(
        "UPDATE campaigns SET status = 'sending', audience = 199,
             started_at = now() - interval '1 minute' WHERE id = $1",
    )
    .bind(first)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE subscribers SET created_at = now() - interval '1 day',
             confirmed_at = now() - interval '1 day' WHERE id <> $1",
    )
    .bind(late)
    .execute(&mut *tx)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO campaign_sends (tenant_id, campaign_id, subscriber_id, status, skip_reason, token_hash)
         SELECT s.tenant_id, $1, s.id, CASE WHEN s.id = $2 THEN 'sent' ELSE 'skipped' END,
                CASE WHEN s.id = $2 THEN NULL ELSE 'no_consent' END,
                CASE WHEN s.id = $2 THEN sha256('late') END
         FROM subscribers s",
    )
    .bind(first)
    .bind(late)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let second = c.campaign().await;
    let refused = c.schedule(second, None).await.unwrap_err();
    assert_eq!(numbers(refused), [Some(199), Some(200), Some(4)]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_batch_that_commits_during_an_admission_is_counted_once(db: PgPool) {
    let c = setup(&db).await;
    let first = c.campaign().await;
    let second = c.campaign().await;
    c.schedule(first, None).await.unwrap();
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    sqlx::query(
        "UPDATE campaigns SET status = 'sending', audience = 198, started_at = now() WHERE id = $1",
    )
    .bind(first)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mut batch = tenant_tx(&db, c.shop.tenant).await.unwrap();
    sqlx::query("LOCK TABLE campaign_sends IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *batch)
        .await
        .unwrap();
    for sql in [
        "SET LOCAL ROLE app_runtime",
        "INSERT INTO email_messages (tenant_id, stream, template, idempotency_key, to_email, locale, subject)
         SELECT tenant_id, 'marketing', 'campaign', 'batch:' || id, email, 'cs', 'x' FROM subscribers",
        "INSERT INTO campaign_sends (tenant_id, campaign_id, subscriber_id, status, token_hash)
         SELECT s.tenant_id, c.id, s.id, 'sent', sha256(s.email::bytea)
         FROM subscribers s, campaigns c WHERE c.status = 'sending'",
    ] {
        sqlx::query(sql).execute(&mut *batch).await.unwrap();
    }
    let admission = async { c.schedule(second, None).await };
    let commit = async {
        testkit::until_waiting(&db, 1).await;
        batch.commit().await.unwrap();
    };
    let (admitted, ()) = tokio::join!(admission, commit);
    assert_eq!(
        numbers(admitted.unwrap_err()),
        [Some(198), Some(200), Some(3)]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn publishing_waits_for_prices_instead_of_blocking_them(db: PgPool) {
    let c = setup(&db).await;
    let tenant = c.shop.tenant;
    let mut drafts = Vec::new();
    for sku in ["A", "B"] {
        let input = products::ProductInput {
            status: ProductStatus::Draft,
            ..testkit::catalog::product_input(sku, 1)
        };
        let product = testkit::catalog::create(&c.runtime, tenant, &input).await;
        drafts.push(product.id);
    }
    let publish = async |tx: &mut platform::db::TenantTx, id| {
        products::set_status(tx, "boss", id, ProductStatus::Active).await
    };
    let mut prices_first = tenant_tx(&c.runtime, tenant).await.unwrap();
    commerce::pricing::refresh_category_sales(&mut prices_first)
        .await
        .unwrap();
    let other = async {
        let mut tx = tenant_tx(&c.runtime, tenant).await.unwrap();
        publish(&mut tx, drafts[1]).await?;
        tx.commit().await.map_err(Error::from)
    };
    let holder = async {
        testkit::until_waiting(&db, 1).await;
        publish(&mut prices_first, drafts[0]).await?;
        prices_first.commit().await.map_err(Error::from)
    };
    let (other, holder) = tokio::join!(other, holder);
    assert!(other.is_ok() && holder.is_ok(), "{other:?} {holder:?}");
}

async fn delete_category(c: &Ctx, id: Uuid) -> Result<(), Error> {
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await?;
    categories::delete(&mut tx, "boss", id).await?;
    Ok(tx.commit().await?)
}

#[sqlx::test(migrations = "../../migrations")]
async fn publishing_and_deleting_its_category_do_not_block_each_other(db: PgPool) {
    let c = setup(&db).await;
    let category = testkit::catalog::category(&c.runtime, c.shop.tenant, "hrnky", None)
        .await
        .id;
    let input = products::ProductInput {
        status: ProductStatus::Draft,
        category_ids: vec![category],
        ..testkit::catalog::product_input("MUG", 1)
    };
    let draft = testkit::catalog::create(&c.runtime, c.shop.tenant, &input).await;
    let mut publisher = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    commerce::pricing::refresh_category_sales(&mut publisher)
        .await
        .unwrap();
    let publish = async {
        testkit::until_waiting(&db, 1).await;
        products::set_status(&mut publisher, "boss", draft.id, ProductStatus::Active).await?;
        publisher.commit().await.map_err(Error::from)
    };
    let (deleted, published) = tokio::join!(delete_category(&c, category), publish);
    assert!(
        deleted.is_ok() && published.is_ok(),
        "{deleted:?} {published:?}"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn filing_a_product_and_deleting_the_category_do_not_block_each_other(db: PgPool) {
    let c = setup(&db).await;
    let category = testkit::catalog::category(&c.runtime, c.shop.tenant, "hrnky", None)
        .await
        .id;
    let input = testkit::catalog::product_input("MUG", 1);
    let product = testkit::catalog::create(&c.runtime, c.shop.tenant, &input).await;
    let mut prices = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    commerce::pricing::refresh_category_sales(&mut prices)
        .await
        .unwrap();
    let save = async {
        testkit::until_waiting(&db, 1).await;
        let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await?;
        let filed = products::ProductInput {
            category_ids: vec![category],
            ..products::product_input(&product)
        };
        products::replace(&mut tx, "boss", product.id, &filed).await?;
        tx.commit().await.map_err(Error::from)
    };
    let release = async {
        testkit::until_waiting(&db, 2).await;
        prices.commit().await.unwrap();
    };
    let (deleted, saved, ()) = tokio::join!(delete_category(&c, category), save, release);
    assert!(deleted.is_ok(), "{deleted:?}");
    assert!(
        matches!(
            saved,
            Ok(())
                | Err(Error::Validation {
                    code: "unknown_reference",
                    ..
                })
        ),
        "{saved:?}"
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
    let after = c.run(waiting, Utc::now()).await;
    assert_eq!(after.status, CampaignStatus::Draft);
    assert!(after.stopped_by_closing && after.scheduled_at.is_none());
    let after = c.run(half_sent, Utc::now()).await;
    assert_eq!(after.status, CampaignStatus::Cancelled);
    assert!(after.stopped_by_closing && after.finished_at.is_some());
    assert_eq!(after.stats.recipients, 0);
    let later = Utc::now() + Duration::days(3);
    let planned = c.schedule(waiting, Some(later)).await.unwrap();
    assert_eq!(planned.status, CampaignStatus::Scheduled);

    testkit::subscribed(&c.runtime, c.shop.tenant, "launch").await;
    assert!(!c.schedule(waiting, None).await.unwrap().stopped_by_closing);
    let after = c.run(waiting, Utc::now()).await;
    assert_eq!((after.status, after.stats.sent), (CampaignStatus::Sent, 3));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_newsletter_that_waits_in_the_queue_is_not_delivered_after_the_closing(db: PgPool) {
    let c = setup(&db).await;
    let id = c.campaign().await;
    c.schedule(id, None).await.unwrap();
    assert_eq!(c.run(id, Utc::now()).await.stats.recipients, 3);

    testkit::closed(&c.runtime, c.shop.tenant).await;
    let mut tx = tenant_tx(&c.runtime, c.shop.tenant).await.unwrap();
    let queued: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM email_messages WHERE template = 'campaign'")
            .fetch_all(&mut *tx)
            .await
            .unwrap();
    assert_eq!(queued.len(), 3);
    for message in queued {
        let refusal = campaigns::delivery_refusal(&mut tx, message).await.unwrap();
        assert_eq!(refusal, Some("shop_closed"));
    }
}
