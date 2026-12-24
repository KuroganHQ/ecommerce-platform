use chrono::NaiveDate;
use commerce::inventory::{self, Adjustment};
use commerce::notifications::{self, Step};
use commerce::orders::{CREATED_EVENT, PAID_EVENT};
use commerce::staff_mail::{self, StaffEmailChange};
use platform::db::tenant_tx;
use serde_json::json;
use sqlx::PgPool;
use testkit::smtp::{FakeSmtp, Mode};
use testkit::storefront::Shop;
use uuid::Uuid;

const ADMIN: &str = "http://admin.localhost:8080";

async fn shop(db: &PgPool) -> (PgPool, Shop) {
    let runtime = testkit::runtime_pool(db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "staff-mail").await;
    for (user, role) in [("owner", "owner"), ("admin", "admin"), ("clerk", "staff")] {
        testkit::staff(&runtime, shop.tenant, user, role).await;
    }
    (runtime, shop)
}

async fn placed_order(runtime: &PgPool, shop: &Shop, method: &str, payment: &str) -> Uuid {
    let order =
        testkit::storefront::raw_order(runtime, shop, shop.cz, "CZK", 25_800, 2, "confirmed").await;
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    sqlx::query(
        "UPDATE orders SET shipping_method_snapshot = $2, payment_method = $3, payment_status = $4
         WHERE id = $1",
    )
    .bind(order)
    .bind(json!({ "id": order, "carrier": "ppl", "name": "PPL Parcel", "price_minor": 0 }))
    .bind(method)
    .bind(payment)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    order
}

async fn member(runtime: &PgPool, shop: &Shop, user: &str) -> Uuid {
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    sqlx::query_scalar("SELECT id FROM staff_members WHERE user_id = $1")
        .bind(user)
        .fetch_one(&mut *tx)
        .await
        .unwrap()
}

async fn switch(
    runtime: &PgPool,
    shop: &Shop,
    actor: &str,
    user: &str,
    new_order: Option<bool>,
    low_stock: Option<bool>,
) -> Result<(), &'static str> {
    let id = member(runtime, shop, user).await;
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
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

struct Mail {
    id: Uuid,
    to: String,
    subject: String,
    text: String,
}

async fn mails(runtime: &PgPool, shop: &Shop) -> Vec<Mail> {
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    sqlx::query_as::<_, (Uuid, String, String, String)>(
        "SELECT id, to_email, subject, body_text FROM email_messages ORDER BY id",
    )
    .fetch_all(&mut *tx)
    .await
    .unwrap()
    .into_iter()
    .map(|(id, to, subject, text)| Mail {
        id,
        to,
        subject,
        text,
    })
    .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_new_order_reaches_the_people_who_want_it_in_the_shops_language(db: PgPool) {
    let (runtime, shop) = shop(&db).await;
    let first = placed_order(&runtime, &shop, "cod", "unpaid").await;
    for _ in 0..2 {
        staff_mail::new_order(&runtime, ADMIN, shop.tenant, first, CREATED_EVENT)
            .await
            .unwrap();
    }
    let sent = mails(&runtime, &shop).await;
    assert_eq!(sent.len(), 1, "owners by default, once per order");
    assert_eq!(sent[0].to, "owner@example.test");
    assert_eq!(sent[0].subject, "Nová objednávka 1 – staff-mail");
    let link = format!("{ADMIN}/orders/{first}?shop={}", shop.tenant);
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

    switch(&runtime, &shop, "owner", "owner", Some(false), None)
        .await
        .unwrap();
    switch(&runtime, &shop, "clerk", "clerk", Some(true), None)
        .await
        .unwrap();
    switch(&runtime, &shop, "admin", "admin", Some(true), None)
        .await
        .unwrap();
    let second = placed_order(&runtime, &shop, "cod", "unpaid").await;
    staff_mail::new_order(&runtime, ADMIN, shop.tenant, second, CREATED_EVENT)
        .await
        .unwrap();
    let to: Vec<String> = mails(&runtime, &shop)
        .await
        .into_iter()
        .skip(1)
        .map(|m| m.to)
        .collect();
    assert_eq!(to, ["admin@example.test", "clerk@example.test"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_online_order_is_emailed_once_paid_and_any_other_when_placed(db: PgPool) {
    let (runtime, shop) = shop(&db).await;
    for (method, on_placement, on_payment, said) in [
        ("stripe", 0, 1, "Platba kartou (zaplaceno)"),
        ("bank_transfer", 1, 0, "Bankovní převod (zatím nezaplaceno)"),
        ("cod", 1, 0, "Dobírka (zatím nezaplaceno)"),
    ] {
        let before = mails(&runtime, &shop).await.len();
        let order = placed_order(&runtime, &shop, method, "unpaid").await;
        staff_mail::new_order(&runtime, ADMIN, shop.tenant, order, CREATED_EVENT)
            .await
            .unwrap();
        let placed = mails(&runtime, &shop).await.len();
        assert_eq!(placed - before, on_placement, "{method} placed");

        let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
        sqlx::query("UPDATE orders SET payment_status = 'paid' WHERE id = $1")
            .bind(order)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        for event in [PAID_EVENT, CREATED_EVENT, PAID_EVENT] {
            staff_mail::new_order(&runtime, ADMIN, shop.tenant, order, event)
                .await
                .unwrap();
        }
        let sent = mails(&runtime, &shop).await;
        assert_eq!(sent.len() - placed, on_payment, "{method} paid");
        let text = &sent.last().unwrap().text;
        assert!(text.contains(said), "{method}: {text}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_switch_their_own_emails_and_admins_switch_anyones(db: PgPool) {
    let (runtime, shop) = shop(&db).await;
    let on = Some(true);
    assert_eq!(
        switch(&runtime, &shop, "clerk", "owner", on, None).await,
        Err("not_found")
    );
    assert_eq!(
        switch(&runtime, &shop, "clerk", "clerk", None, on).await,
        Ok(())
    );
    assert_eq!(
        switch(&runtime, &shop, "admin", "owner", Some(false), None).await,
        Ok(())
    );
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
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
    let (runtime, shop) = shop(&db).await;
    switch(&runtime, &shop, "clerk", "clerk", Some(true), None)
        .await
        .unwrap();
    let order = placed_order(&runtime, &shop, "cod", "unpaid").await;
    staff_mail::new_order(&runtime, ADMIN, shop.tenant, order, CREATED_EVENT)
        .await
        .unwrap();
    let clerk = member(&runtime, &shop, "clerk").await;
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    commerce::staff::remove(&mut tx, "owner", clerk)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let smtp = FakeSmtp::start(Mode::Accept).await;
    for m in mails(&runtime, &shop).await {
        let step = notifications::deliver(&runtime, &smtp.mailer(), None, shop.tenant, m.id)
            .await
            .unwrap();
        assert_eq!(step, Step::Done);
    }
    let received = smtp.received();
    assert_eq!(received.len(), 1);
    assert!(received[0].contains("To: owner@example.test"));
}

async fn set_limit(runtime: &PgPool, shop: &Shop, limit: Option<i32>) {
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    staff_mail::set_low_stock_limit(&mut tx, "owner", limit)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn stock(runtime: &PgPool, shop: &Shop, variant: usize, on_hand: i32) {
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    inventory::adjust(
        &mut tx,
        "owner",
        shop.variants[variant],
        &Uuid::now_v7().to_string(),
        &Adjustment {
            delta: None,
            on_hand: Some(on_hand),
            note: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
}

async fn daily(runtime: &PgPool, shop: &Shop, day: u32) -> Vec<Mail> {
    let before = mails(runtime, shop).await.len();
    let day = NaiveDate::from_ymd_opt(2026, 10, day).unwrap();
    staff_mail::stock(runtime, ADMIN, shop.tenant, day)
        .await
        .unwrap();
    mails(runtime, shop)
        .await
        .into_iter()
        .skip(before)
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_daily_email_names_each_variant_when_it_newly_runs_low_or_out(db: PgPool) {
    let (runtime, shop) = shop(&db).await;
    stock(&runtime, &shop, 0, 0).await;
    assert!(
        daily(&runtime, &shop, 1).await.is_empty(),
        "no limit and nobody asked for it"
    );

    set_limit(&runtime, &shop, Some(5)).await;
    stock(&runtime, &shop, 1, 5).await;
    let first = daily(&runtime, &shop, 2).await;
    assert_eq!(first.len(), 1, "what sold out before anyone was told");
    assert!(first[0].text.contains("TEE-1"), "{}", first[0].text);
    assert!(!first[0].text.contains("TEE-2"), "five is not under five");

    stock(&runtime, &shop, 1, 4).await;
    let low = daily(&runtime, &shop, 3).await;
    assert_eq!(low.len(), 1, "the owner, by default once there is a limit");
    assert_eq!(low[0].to, "owner@example.test");
    assert!(low[0].text.contains("TEE-2): 4"), "{}", low[0].text);
    assert!(!low[0].text.contains("TEE-1"), "{}", low[0].text);
    assert!(low[0].text.contains(&format!("{ADMIN}/inventory?shop=")));
    assert!(daily(&runtime, &shop, 4).await.is_empty(), "not every day");

    stock(&runtime, &shop, 1, 0).await;
    let out = daily(&runtime, &shop, 5).await;
    assert_eq!(out.len(), 1, "a low variant that sells out is news again");
    assert!(out[0].text.contains("TEE-2"));

    stock(&runtime, &shop, 1, 3).await;
    assert!(daily(&runtime, &shop, 6).await.is_empty(), "more, not less");
    stock(&runtime, &shop, 1, 9).await;
    assert!(daily(&runtime, &shop, 7).await.is_empty());
    stock(&runtime, &shop, 1, 2).await;
    assert_eq!(daily(&runtime, &shop, 8).await.len(), 1, "low once more");

    for on in [false, true] {
        switch(&runtime, &shop, "owner", "owner", None, Some(on))
            .await
            .unwrap();
        let again = daily(&runtime, &shop, 9 + u32::from(on)).await;
        assert_eq!(again.len(), usize::from(on));
        for mail in again {
            assert!(mail.text.contains("TEE-1") && mail.text.contains("TEE-2"));
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn without_a_limit_only_sold_out_variants_reach_those_who_asked(db: PgPool) {
    let (runtime, shop) = shop(&db).await;
    switch(&runtime, &shop, "clerk", "clerk", None, Some(true))
        .await
        .unwrap();
    stock(&runtime, &shop, 0, 0).await;
    stock(&runtime, &shop, 1, 1).await;
    let sent = daily(&runtime, &shop, 1).await;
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
        let runtime = testkit::runtime_pool(&db, 4).await;
        let shop = testkit::storefront::shop(&runtime, slug).await;
        testkit::staff(&runtime, shop.tenant, "owner", "owner").await;
        set_limit(&runtime, &shop, Some(20)).await;
        let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
        sqlx::query("UPDATE inventory_levels SET track = false WHERE variant_id = $1")
            .bind(shop.variants[0])
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("UPDATE products SET status = $1")
            .bind(status)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let sent = daily(&runtime, &shop, 1).await;
        assert_eq!(sent.len(), usize::from(named), "{status}");
        for mail in sent {
            assert!(mail.text.contains("TEE-2") && !mail.text.contains("TEE-1"));
        }
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_long_daily_email_names_fifty_variants_and_counts_the_rest(db: PgPool) {
    let (runtime, shop) = shop(&db).await;
    set_limit(&runtime, &shop, Some(1)).await;
    let mut tx = tenant_tx(&runtime, shop.tenant).await.unwrap();
    sqlx::query(
        "INSERT INTO variants (tenant_id, product_id, sku, position, option_values)
         SELECT $1, $2, 'BULK-' || n, n, jsonb_build_object('size', n::text)
         FROM generate_series(10, 69) n",
    )
    .bind(shop.tenant)
    .bind(shop.product)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let sent = daily(&runtime, &shop, 1).await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].text.matches("BULK-").count(), 50);
    assert!(sent[0].text.contains("A další: 10"), "{}", sent[0].text);
}
