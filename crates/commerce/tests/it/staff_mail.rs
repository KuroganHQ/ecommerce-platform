use chrono::NaiveDate;
use commerce::inventory::{self, Adjustment};
use commerce::notifications::{self, Step};
use commerce::orders::{CREATED_EVENT, PAID_EVENT};
use commerce::staff_mail::{self, StaffEmailChange};
use platform::db::{TenantTx, tenant_tx};
use serde_json::json;
use sqlx::PgPool;
use testkit::smtp::{FakeSmtp, Mode};
use testkit::storefront::Shop;
use uuid::Uuid;

const ADMIN: &str = "http://admin.localhost:8080";

struct Mail {
    id: Uuid,
    to: String,
    subject: String,
    text: String,
    html: String,
}

struct Fixture {
    db: PgPool,
    shop: Shop,
}

async fn fixture(db: &PgPool) -> Fixture {
    let db = testkit::runtime_pool(db, 4).await;
    let shop = testkit::storefront::shop(&db, "staff-mail").await;
    for (user, role) in [("owner", "owner"), ("admin", "admin"), ("clerk", "staff")] {
        testkit::staff(&db, shop.tenant, user, role).await;
    }
    Fixture { db, shop }
}

impl Fixture {
    async fn tx(&self) -> TenantTx {
        tenant_tx(&self.db, self.shop.tenant).await.unwrap()
    }

    async fn update(&self, sql: &'static str, id: Uuid) {
        let mut tx = self.tx().await;
        sqlx::query(sql).bind(id).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn order(&self, method: &str) -> Uuid {
        let (db, shop) = (&self.db, &self.shop);
        let order =
            testkit::storefront::raw_order(db, shop, shop.cz, "CZK", 25_800, 2, "confirmed").await;
        let mut tx = self.tx().await;
        sqlx::query(
            "UPDATE orders SET shipping_method_snapshot = $2, payment_method = $3 WHERE id = $1",
        )
        .bind(order)
        .bind(json!({ "id": order, "carrier": "ppl", "name": "PPL Parcel", "price_minor": 0 }))
        .bind(method)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        order
    }

    async fn announce(&self, order: Uuid, event: &str) {
        staff_mail::new_order(&self.db, ADMIN, self.shop.tenant, order, event)
            .await
            .unwrap();
    }

    async fn member(&self, user: &str) -> Uuid {
        sqlx::query_scalar("SELECT id FROM staff_members WHERE user_id = $1")
            .bind(user)
            .fetch_one(&mut *self.tx().await)
            .await
            .unwrap()
    }

    async fn try_switch(
        &self,
        actor: &str,
        user: &str,
        new_order: Option<bool>,
        low_stock: Option<bool>,
    ) -> Result<(), &'static str> {
        let id = self.member(user).await;
        let mut tx = self.tx().await;
        let change = StaffEmailChange {
            new_order,
            low_stock,
        };
        staff_mail::change(&mut tx, actor, id, &change)
            .await
            .map_err(|e| e.code())?;
        tx.commit().await.unwrap();
        Ok(())
    }

    async fn switch(&self, user: &str, new_order: Option<bool>, low_stock: Option<bool>) {
        let done = self.try_switch(user, user, new_order, low_stock).await;
        done.unwrap();
    }

    async fn set_limit(&self, limit: Option<i32>) {
        let mut tx = self.tx().await;
        staff_mail::set_low_stock_limit(&mut tx, "owner", limit)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn stock(&self, variant: usize, on_hand: i32) {
        let mut tx = self.tx().await;
        let count = Adjustment {
            delta: None,
            on_hand: Some(on_hand),
            note: None,
        };
        let key = Uuid::now_v7().to_string();
        inventory::adjust(&mut tx, "owner", self.shop.variants[variant], &key, &count)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn mails(&self) -> Vec<Mail> {
        sqlx::query_as::<_, (Uuid, String, String, String, String)>(
            "SELECT id, to_email, subject, body_text, html FROM email_messages ORDER BY id",
        )
        .fetch_all(&mut *self.tx().await)
        .await
        .unwrap()
        .into_iter()
        .map(|(id, to, subject, text, html)| Mail {
            id,
            to,
            subject,
            text,
            html,
        })
        .collect()
    }

    async fn daily(&self, day: u32) -> Vec<Mail> {
        let before = self.mails().await.len();
        let day = NaiveDate::from_ymd_opt(2026, 10, day).unwrap();
        staff_mail::stock(&self.db, ADMIN, self.shop.tenant, day)
            .await
            .unwrap();
        self.mails().await.into_iter().skip(before).collect()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_order_reaches_the_people_who_want_it_in_the_shops_language(db: PgPool) {
    let f = fixture(&db).await;
    let first = f.order("cod").await;
    for _ in 0..2 {
        f.announce(first, CREATED_EVENT).await;
    }
    let sent = f.mails().await;
    assert_eq!(sent.len(), 1, "owners by default, once per order");
    assert_eq!(sent[0].to, "owner@example.test");
    assert_eq!(sent[0].subject, "Nová objednávka 1 – staff-mail");
    let link = format!("{ADMIN}/orders/{first}?shop={}", f.shop.tenant);
    for part in [
        "2x Tričko",
        "258,00",
        "PPL Parcel",
        "Dobírka (zatím nezaplaceno)",
        &link,
    ] {
        assert!(sent[0].text.contains(part), "{part}: {}", sent[0].text);
    }
    assert!(!sent[0].text.contains("buyer@example.com"));

    f.switch("owner", Some(false), None).await;
    f.switch("clerk", Some(true), None).await;
    f.switch("admin", Some(true), None).await;
    let second = f.order("cod").await;
    f.announce(second, CREATED_EVENT).await;
    let to: Vec<String> = f.mails().await.into_iter().skip(1).map(|m| m.to).collect();
    assert_eq!(to, ["admin@example.test", "clerk@example.test"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_online_order_is_emailed_once_paid_and_any_other_when_placed(db: PgPool) {
    let f = fixture(&db).await;
    for (method, on_placement, on_payment, said) in [
        ("stripe", 0, 1, "Online platba (zaplaceno)"),
        ("bank_transfer", 1, 0, "Bankovní převod (zatím nezaplaceno)"),
        ("cod", 1, 0, "Dobírka (zatím nezaplaceno)"),
    ] {
        let before = f.mails().await.len();
        let order = f.order(method).await;
        f.announce(order, CREATED_EVENT).await;
        let placed = f.mails().await.len();
        assert_eq!(placed - before, on_placement, "{method} placed");

        f.update(
            "UPDATE orders SET payment_status = 'paid' WHERE id = $1",
            order,
        )
        .await;
        for event in [PAID_EVENT, CREATED_EVENT, PAID_EVENT] {
            f.announce(order, event).await;
        }
        let sent = f.mails().await;
        assert_eq!(sent.len() - placed, on_payment, "{method} paid");
        let text = &sent.last().unwrap().text;
        assert!(text.contains(said), "{method}: {text}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_switch_their_own_emails_and_admins_switch_anyones(db: PgPool) {
    let f = fixture(&db).await;
    let on = Some(true);
    assert_eq!(
        f.try_switch("clerk", "owner", on, None).await,
        Err("not_found")
    );
    assert_eq!(f.try_switch("clerk", "clerk", None, on).await, Ok(()));
    assert_eq!(
        f.try_switch("admin", "owner", Some(false), None).await,
        Ok(())
    );
    let mut tx = f.tx().await;
    let seen = |emails: staff_mail::StaffEmails| {
        emails
            .items
            .into_iter()
            .map(|m| (m.user_id, m.new_order, m.low_stock))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        seen(staff_mail::get(&mut tx, "clerk").await.unwrap()),
        [("clerk".into(), false, true)]
    );
    assert_eq!(
        seen(staff_mail::get(&mut tx, "admin").await.unwrap()),
        [
            ("owner".into(), false, false),
            ("admin".into(), false, false),
            ("clerk".into(), false, true),
        ]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn someone_removed_from_the_staff_gets_not_even_a_queued_email(db: PgPool) {
    let f = fixture(&db).await;
    f.switch("clerk", Some(true), None).await;
    let order = f.order("cod").await;
    f.announce(order, CREATED_EVENT).await;
    let clerk = f.member("clerk").await;
    let mut tx = f.tx().await;
    commerce::staff::remove(&mut tx, "owner", clerk)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let smtp = FakeSmtp::start(Mode::Accept).await;
    for m in f.mails().await {
        let step = notifications::deliver(&f.db, &smtp.mailer(), None, f.shop.tenant, m.id)
            .await
            .unwrap();
        assert_eq!(step, Step::Done);
    }
    let received = smtp.received();
    assert_eq!(received.len(), 1);
    assert!(received[0].contains("To: owner@example.test"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_daily_email_names_each_variant_when_it_newly_runs_low_or_out(db: PgPool) {
    let f = fixture(&db).await;
    f.stock(0, 0).await;
    assert!(
        f.daily(1).await.is_empty(),
        "no limit and nobody asked for it"
    );

    f.set_limit(Some(5)).await;
    f.stock(1, 5).await;
    let first = f.daily(2).await;
    assert_eq!(first.len(), 1, "what sold out before anyone was told");
    assert!(first[0].text.contains("TEE-1"), "{}", first[0].text);
    assert!(!first[0].text.contains("TEE-2"), "five is not under five");

    f.stock(1, 4).await;
    let low = f.daily(3).await;
    assert_eq!(low.len(), 1, "the owner, by default once there is a limit");
    assert_eq!(low[0].to, "owner@example.test");
    assert!(low[0].text.contains("TEE-2): 4"), "{}", low[0].text);
    assert!(!low[0].text.contains("TEE-1"), "{}", low[0].text);
    assert!(low[0].text.contains(&format!("{ADMIN}/inventory?shop=")));
    assert!(f.daily(4).await.is_empty(), "not every day");

    f.stock(1, 0).await;
    let out = f.daily(5).await;
    assert_eq!(out.len(), 1, "a low variant that sells out is news again");
    assert!(out[0].text.contains("TEE-2"));

    f.stock(1, 3).await;
    assert!(f.daily(6).await.is_empty(), "more, not less");
    f.stock(1, 9).await;
    assert!(f.daily(7).await.is_empty());
    f.stock(1, 2).await;
    assert_eq!(f.daily(8).await.len(), 1, "low once more");

    for on in [false, true] {
        f.switch("owner", None, Some(on)).await;
        let again = f.daily(9 + u32::from(on)).await;
        assert_eq!(again.len(), usize::from(on));
        for mail in again {
            assert!(mail.text.contains("TEE-1") && mail.text.contains("TEE-2"));
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn without_a_limit_only_sold_out_variants_reach_those_who_asked(db: PgPool) {
    let f = fixture(&db).await;
    f.switch("clerk", None, Some(true)).await;
    f.stock(0, 0).await;
    f.stock(1, 1).await;
    let sent = f.daily(1).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].to, "clerk@example.test");
    assert!(sent[0].text.contains("TEE-1"));
    assert!(!sent[0].text.contains("TEE-2"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_daily_email_leaves_out_untracked_stock_and_products_not_on_sale(db: PgPool) {
    for (slug, status, named) in [
        ("on", "active", true),
        ("off", "archived", false),
        ("new", "draft", false),
    ] {
        let db = testkit::runtime_pool(&db, 4).await;
        let shop = testkit::storefront::shop(&db, slug).await;
        testkit::staff(&db, shop.tenant, "owner", "owner").await;
        let f = Fixture { db, shop };
        f.set_limit(Some(20)).await;
        let mut tx = f.tx().await;
        sqlx::query("UPDATE inventory_levels SET track = false WHERE variant_id = $1")
            .bind(f.shop.variants[0])
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("UPDATE products SET status = $1")
            .bind(status)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let sent = f.daily(1).await;
        assert_eq!(sent.len(), usize::from(named), "{status}");
        for mail in sent {
            assert!(mail.text.contains("TEE-2") && !mail.text.contains("TEE-1"));
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_long_daily_email_names_fifty_variants_and_counts_the_rest(db: PgPool) {
    let f = fixture(&db).await;
    f.set_limit(Some(1)).await;
    let mut tx = f.tx().await;
    sqlx::query(
        "INSERT INTO variants (tenant_id, product_id, sku, position, option_values)
         SELECT $1, $2, 'BULK-' || n, n, jsonb_build_object('size', n::text)
         FROM generate_series(10, 69) n",
    )
    .bind(f.shop.tenant)
    .bind(f.shop.product)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let sent = f.daily(1).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].text.matches("BULK-").count(), 50);
    assert!(sent[0].text.contains("A další: 10"), "{}", sent[0].text);
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_first_email_after_a_new_limit_names_what_others_were_already_told(db: PgPool) {
    let f = fixture(&db).await;
    f.switch("clerk", None, Some(true)).await;
    f.stock(0, 0).await;
    assert_eq!(f.daily(1).await.len(), 1, "the clerk knows");

    f.set_limit(Some(5)).await;
    let mut told = f.daily(2).await;
    told.sort_by(|a, b| b.to.cmp(&a.to));
    let to: Vec<&str> = told.iter().map(|m| m.to.as_str()).collect();
    assert_eq!(to, ["owner@example.test", "clerk@example.test"]);
    assert!(told[0].text.contains("TEE-1"), "{}", told[0].text);

    f.set_limit(Some(5)).await;
    assert!(
        f.daily(3).await.is_empty(),
        "saving the same limit is not news"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_repeated_job_tells_nobody_new_and_loses_no_variant(db: PgPool) {
    let f = fixture(&db).await;
    let order = f.order("cod").await;
    f.announce(order, CREATED_EVENT).await;
    f.switch("clerk", Some(true), None).await;
    f.announce(order, CREATED_EVENT).await;
    assert_eq!(f.mails().await.len(), 1, "the order is old news");

    f.set_limit(Some(5)).await;
    f.stock(0, 0).await;
    assert_eq!(f.daily(1).await.len(), 1);
    f.stock(1, 2).await;
    assert!(f.daily(1).await.is_empty());
    let next = f.daily(2).await;
    assert_eq!(next.len(), 1, "low since the first run of the day before");
    assert!(next[0].text.contains("TEE-2"), "{}", next[0].text);
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_link_names_the_shop_and_amounts_are_in_its_language(db: PgPool) {
    let f = fixture(&db).await;
    let order = f.order("cod").await;
    f.update("UPDATE orders SET locale = 'en' WHERE id = $1", order)
        .await;
    f.announce(order, CREATED_EVENT).await;
    f.set_limit(Some(20)).await;
    f.daily(1).await;

    let sent = f.mails().await;
    assert_eq!(sent.len(), 2);
    assert!(sent[0].text.contains("258,00\u{a0}Kč"), "{}", sent[0].text);
    assert!(!sent[0].text.contains("CZK"), "{}", sent[0].text);
    let named = format!("?shop={}", f.shop.tenant);
    for mail in &sent {
        for body in [&mail.text, &mail.html] {
            assert_eq!(
                body.matches(ADMIN).count(),
                body.matches(&named).count(),
                "{body}"
            );
        }
    }
}
