use std::time::Duration;

use axum::http::StatusCode;
use commerce::payments::{MethodKind, PaymentMethodInput};
use commerce::shipping::{Carrier, ShippingMethodInput};
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

pub(crate) struct Ctx {
    pub(crate) s: api::AppState,
    pub(crate) shop: Shop,
    pub(crate) runtime: PgPool,
    pub(crate) pickup: Uuid,
    employee: String,
    _jwks: Jwks,
}

pub(crate) async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "phone").await;
    let s = state(runtime.clone(), &jwks, Duration::from_secs(30));
    let mut tx = platform::db::tenant_tx(&runtime, shop.tenant)
        .await
        .unwrap();
    let pickup = commerce::shipping::create(
        &mut tx,
        "t",
        &ShippingMethodInput {
            market_id: shop.cz,
            carrier: Carrier::PacketaPickup,
            name_i18n: [("cs".to_owned(), "Zásilkovna".to_owned())].into(),
            description_i18n: Default::default(),
            price_minor: 7900,
            free_over_minor: None,
            weight_tiers: vec![],
            cod_allowed: true,
            cod_fee_minor: 3900,
            active: true,
            position: 0,
            delivery_days: None,
            counter_recording_confirmed: false,
        },
    )
    .await
    .unwrap()
    .id;
    for kind in [
        MethodKind::Stripe,
        MethodKind::BankTransfer,
        MethodKind::Cod,
    ] {
        commerce::payments::configure(
            &mut tx,
            "t",
            &s.checkout.payments,
            shop.cz,
            kind,
            &PaymentMethodInput {
                enabled: Some(true),
                position: Some(0),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    }
    tx.commit().await.unwrap();
    testkit::staff(&runtime, shop.tenant, "employee", "staff").await;
    Ctx {
        s,
        shop,
        runtime,
        pickup,
        employee: sign(&claims("employee")),
        _jwks: jwks,
    }
}

impl Ctx {
    pub(crate) async fn admin(
        &self,
        call: Call<'_>,
    ) -> (StatusCode, Value, axum::response::Response) {
        call.token(&self.employee)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await
    }

    pub(crate) fn order(&self, payment: &str) -> Value {
        json!({
            "market_id": self.shop.cz,
            "lines": [{"variant_id": self.shop.variants[0], "quantity": 2}],
            "contact": {"email": "jana@example.test", "phone": "+420 777 123 456"},
            "addresses": {"billing": {"name": "Jana Nováková", "street": "Dlouhá 12",
                "city": "Praha", "postal_code": "110 00", "country": "CZ"}},
            "shipping": {"method_id": self.pickup, "pickup_point": {"id": "1234",
                "name": "Z-BOX Praha 1", "street": "Dlouhá 1", "city": "Praha",
                "zip": "110 00", "country": "CZ"}},
            "payment": {"method": payment},
        })
    }

    pub(crate) async fn create(
        &self,
        order: &Value,
        total_minor: i64,
        key: &str,
    ) -> (StatusCode, Value, axum::response::Response) {
        let body = json!({"order": order, "total_minor": total_minor, "currency": "CZK"});
        self.admin(Call::post("/admin/v1/orders", body).key(key))
            .await
    }

    async fn detail(&self, created: &Value) -> Value {
        let path = format!("/admin/v1/orders/{}", created["order_id"].as_str().unwrap());
        let (status, body, _) = self.admin(Call::get(&path)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

impl Ctx {
    pub(crate) async fn preview(&self, order: &Value) -> (StatusCode, Value) {
        let (status, body, _) = self
            .admin(Call::post("/admin/v1/orders/preview", order.clone()))
            .await;
        (status, body)
    }

    async fn shopper(&self, call: Call<'_>) -> (StatusCode, Value) {
        let (status, body, _) = call
            .header("x-storefront-token", self.shop.token.clone())
            .header("x-market", self.shop.cz.to_string())
            .header("x-shop-origin", self.shop.origin.as_str())
            .header("x-client-ip", "203.0.113.7")
            .send(&self.s)
            .await;
        (status, body)
    }

    async fn one<T>(&self, sql: &'static str) -> T
    where
        T: for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres> + Send + Unpin,
    {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query_scalar(sql).fetch_one(&mut *tx).await.unwrap()
    }

    async fn run(&self, sql: &'static str) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query(sql).execute(&mut *tx).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn stock(&self, on_hand: i32) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        commerce::inventory::adjust(
            &mut tx,
            "t",
            self.shop.variants[0],
            &format!("to-{on_hand}"),
            &commerce::inventory::Adjustment {
                delta: None,
                on_hand: Some(on_hand),
                note: None,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn confirmation(&self) -> String {
        self.one("SELECT body_text FROM email_messages WHERE template = 'order_confirmation'")
            .await
    }

    async fn process_events(&self) {
        let ids: Vec<Uuid> = sqlx::query_scalar(
            "SELECT id FROM platform.provider_events WHERE processed_at IS NULL ORDER BY received_at",
        )
        .fetch_all(&self.runtime)
        .await
        .unwrap();
        for id in ids {
            commerce::payments::stripe::process_event(&self.runtime, &self.s.checkout.payments, id)
                .await
                .unwrap();
        }
    }

    async fn owner(&self) -> String {
        testkit::staff(&self.runtime, self.shop.tenant, "owner", "owner").await;
        sign(&claims("owner"))
    }

    async fn take_cards(&self) {
        let owner = self.owner().await;
        let (status, body, _) = Call::post("/admin/v1/payments/stripe/onboarding", json!({}))
            .token(&owner)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        assert!(status.is_success(), "{body}");
        self.process_events().await;
    }

    async fn take_transfers(&self) {
        let owner = self.owner().await;
        let path = format!("/admin/v1/markets/{}/bank-account", self.shop.cz);
        let account = json!({"iban": "CZ6508000000192000145399", "account_name": "Demo"});
        let (status, body, _) = Call::put(&path, account)
            .token(&owner)
            .tenant(self.shop.tenant)
            .send(&self.s)
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}

const LEFT_BEHIND: &str = "SELECT (SELECT count(*) FROM carts) + (SELECT count(*) FROM orders)
    + (SELECT count(*) FROM order_numbers) + (SELECT count(*) FROM email_messages)
    + (SELECT count(*) FROM audit_log) + (SELECT coalesce(sum(reserved), 0) FROM inventory_levels)";

fn history(detail: &Value) -> Vec<(&str, &str)> {
    detail["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| (e["kind"].as_str().unwrap(), e["actor"].as_str().unwrap()))
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn cash_on_delivery_taken_by_phone_is_confirmed_at_once(db: PgPool) {
    let c = setup(db).await;
    let before: i64 = c.one(LEFT_BEHIND).await;
    let (status, preview) = c.preview(&c.order("cod")).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let checkout = &preview["checkout"];
    assert_eq!(checkout["totals"]["total"]["amount_minor"], 37_600);
    assert_eq!(checkout["missing"], json!([]));
    assert_eq!(preview["short"], json!([]));
    assert_eq!(
        c.one::<i64>(LEFT_BEHIND).await,
        before,
        "a preview stores nothing"
    );

    let (status, created, _) = c.create(&c.order("cod"), 37_600, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["number"], "100001");
    let detail = c.detail(&created).await;
    let order = &detail["order"];
    assert_eq!(order["status"], "confirmed");
    assert_eq!(order["payment"]["expires_at"], Value::Null);
    assert_eq!(order["total"]["amount_minor"], 37_600);
    assert_eq!(order["shipping"]["pickup_point"]["id"], "1234");
    assert_eq!(order["email"], "jana@example.test");
    assert_eq!(
        history(&detail),
        [("placed", "employee"), ("terms_sent", "employee")]
    );
    let email = c.confirmation().await;
    assert!(email.contains("/pages/obchodni-podminky"), "{email}");
    assert!(email.contains("/pages/odstoupeni-od-smlouvy"), "{email}");
    assert_eq!(
        c.one::<i64>("SELECT count(*) FROM consent_records").await,
        0,
        "nobody agreed to marketing"
    );

    testkit::staff(&c.runtime, c.shop.tenant, "admin", "admin").await;
    let (status, log, _) = Call::get("/admin/v1/audit-log")
        .token(&sign(&claims("admin")))
        .tenant(c.shop.tenant)
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{log}");
    let entry = &log["items"][0];
    assert_eq!(entry["action"], "order.created", "{log}");
    assert_eq!(entry["entity_id"], created["order_id"], "{log}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_card_order_is_paid_from_the_email_on_a_device_that_never_visited_the_shop(db: PgPool) {
    let c = setup(db).await;
    c.take_cards().await;
    let (status, created, _) = c.create(&c.order("stripe"), 33_700, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let email = c.confirmation().await;
    assert!(email.contains("Zaplatit objednávku: http"), "{email}");
    let token = email.split("/o/").nth(1).unwrap()[..64].to_owned();

    let page = format!("/storefront/v1/orders/{token}");
    let (status, view) = c.shopper(Call::get(&page)).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["status"], "pending");
    assert_eq!(view["payment"]["can_pay"], true);
    let attempt = |action: &str| {
        format!(
            "{page}/payment-attempts/{}/{action}",
            view["payment"]["attempt"]["id"].as_str().unwrap()
        )
    };
    let (init, simulate) = (attempt("init"), attempt("simulate"));
    let (status, started) = c.shopper(Call::post(&init, json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let pay = || c.shopper(Call::post(&simulate, json!({"outcome": "succeeded"})));
    let ((phone, body), (laptop, _)) = tokio::join!(pay(), pay());
    assert_eq!(phone, StatusCode::ACCEPTED, "{body}");
    assert_eq!(laptop, StatusCode::ACCEPTED);
    c.process_events().await;

    let (_, view) = c.shopper(Call::get(&page)).await;
    assert_eq!(view["status"], "confirmed");
    assert_eq!(view["payment"]["status"], "paid");
    assert_eq!(
        view["payment"]["can_pay"], false,
        "the right to pay is used up"
    );
    assert_eq!(view["exception"], Value::Null, "two devices, one payment");
    let detail = c.detail(&created).await;
    assert_eq!(detail["attempts"].as_array().unwrap().len(), 1);
    let received = |e: &&(&str, &str)| e.0 == "payment_succeeded";
    assert_eq!(history(&detail).iter().filter(received).count(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unpaid_transfer_holds_its_stock_for_seven_days_and_is_then_cancelled(db: PgPool) {
    let c = setup(db).await;
    c.take_transfers().await;
    c.run("UPDATE payment_methods SET timeout_minutes = 60")
        .await;
    let (status, created, _) = c.create(&c.order("bank_transfer"), 33_700, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let reserved = "SELECT sum(reserved)::int FROM inventory_levels";
    assert_eq!(c.one::<i32>(reserved).await, 2);
    let days: f64 = c
        .one(
            "SELECT (extract(epoch FROM o.payment_expires_at - o.placed_at) / 86400)::float8
             FROM orders o JOIN payment_attempts a
               ON a.order_id = o.id AND a.expires_at = o.payment_expires_at",
        )
        .await;
    assert_eq!(days, 7.0);
    let html: String = c
        .one("SELECT html FROM email_messages WHERE template = 'order_confirmation'")
        .await;
    assert!(html.contains("<svg") && html.contains("100001"), "{html}");

    let urls = commerce::storefront::PublicUrls::default();
    let expire = async || {
        commerce::payments::expire_due(&c.runtime, &c.s.checkout.payments, &urls, 100)
            .await
            .unwrap()
    };
    c.run("UPDATE orders SET payment_expires_at = now() + interval '1 minute'")
        .await;
    assert_eq!(expire().await, 0);
    c.run("UPDATE orders SET payment_expires_at = now() - interval '1 minute'")
        .await;
    assert_eq!(expire().await, 1);
    assert_eq!(c.detail(&created).await["order"]["status"], "cancelled");
    assert_eq!(c.one::<i32>(reserved).await, 0);
    let told: String = c
        .one("SELECT to_email FROM email_messages WHERE template = 'order_cancelled'")
        .await;
    assert_eq!(told, "jana@example.test");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_same_request_makes_one_order(db: PgPool) {
    let c = setup(db).await;
    c.stock(2).await;
    let order = c.order("cod");
    let ((s1, first, _), (s2, second, _)) = tokio::join!(
        c.create(&order, 37_600, "same"),
        c.create(&order, 37_600, "same")
    );
    assert_eq!(
        (s1, s2),
        (StatusCode::CREATED, StatusCode::CREATED),
        "{first} {second}"
    );
    assert_eq!(first, second);
    let (status, third, res) = c.create(&order, 37_600, "same").await;
    assert_eq!(
        status,
        StatusCode::CREATED,
        "the stock is gone, the answer stays: {third}"
    );
    assert_eq!(third, first);
    assert_eq!(res.headers()["idempotent-replayed"], "true");
    assert_eq!(c.one::<i64>("SELECT count(*) FROM orders").await, 1);
    assert_eq!(c.one::<i64>("SELECT count(*) FROM email_messages").await, 1);
    let (status, body, _) = c.create(&order, 37_601, "same").await;
    assert_eq!(
        (status, &body["code"]),
        (StatusCode::CONFLICT, &json!("idempotency_conflict"))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_since_the_preview_is_refused_with_the_new_total(db: PgPool) {
    let c = setup(db).await;
    let order = c.order("cod");
    let euros = json!({"order": order, "total_minor": 37_600, "currency": "EUR"});
    let (status, refused, _) = c
        .admin(Call::post("/admin/v1/orders", euros).key("currency"))
        .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "price_changed");
    let shown = &refused["preview"]["checkout"]["totals"]["total"];
    assert_eq!(shown["amount_minor"], 37_600, "the same number");
    assert_eq!(shown["currency"], "CZK", "of another currency");
    testkit::pricing::set_prices(
        &c.runtime,
        c.shop.tenant,
        c.shop.czk,
        &[(c.shop.variants[0], 13_000)],
    )
    .await;
    let total = |b: &Value| b["preview"]["checkout"]["totals"]["total"]["amount_minor"].clone();
    let (status, refused, _) = c.create(&order, 37_600, "price").await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "price_changed");
    assert_eq!(total(&refused), 37_800);

    c.stock(1).await;
    let (status, refused, _) = c.create(&order, 37_800, "stock").await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "insufficient_stock");
    assert_eq!(total(&refused), 24_800);
    assert_eq!(
        refused["preview"]["short"],
        json!([{"variant_id": c.shop.variants[0], "requested": 2, "available": 1}])
    );

    c.stock(10).await;
    c.run("UPDATE payment_methods SET enabled = false WHERE kind = 'cod'")
        .await;
    let (status, refused, _) = c.create(&order, 37_800, "method").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["code"], "unknown_payment_method");
    assert_eq!(c.one::<i64>("SELECT count(*) FROM orders").await, 0);
    assert_eq!(c.one::<i64>("SELECT count(*) FROM carts").await, 0);
    c.run("UPDATE payment_methods SET enabled = true").await;
    let (status, created, _) = c.create(&order, 37_800, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    assert_eq!(created["number"], "100001", "no refusal used up a number");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_belongs_to_the_chosen_customer_and_nothing_of_another_shop_fits(db: PgPool) {
    let c = setup(db).await;
    let other = testkit::storefront::shop(&c.runtime, "other").await;
    let customer = async |tenant: Uuid| -> Uuid {
        let mut tx = platform::db::tenant_tx(&c.runtime, tenant).await.unwrap();
        let id = sqlx::query_scalar(
            "INSERT INTO customers (tenant_id, email, locale)
             VALUES ($1, 'known@example.test', 'cs') RETURNING id",
        )
        .bind(tenant)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
        id
    };
    let (own, foreign) = (customer(c.shop.tenant).await, customer(other.tenant).await);
    let with = |field: &str, value: Value| {
        let mut order = c.order("cod");
        order[field] = value;
        order
    };
    let line = |variant: Uuid| json!([{"variant_id": variant, "quantity": 2}]);
    for (theirs, unknown, status) in [
        (
            with("market_id", json!(other.cz)),
            with("market_id", json!(Uuid::now_v7())),
            StatusCode::NOT_FOUND,
        ),
        (
            with("customer_id", json!(foreign)),
            with("customer_id", json!(Uuid::now_v7())),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
        (
            with("lines", line(other.variants[0])),
            with("lines", line(Uuid::now_v7())),
            StatusCode::UNPROCESSABLE_ENTITY,
        ),
    ] {
        let (theirs, unknown) = (c.preview(&theirs).await, c.preview(&unknown).await);
        assert_eq!(theirs.0, status, "{}", theirs.1);
        assert_eq!(theirs, unknown, "it is not told that it exists elsewhere");
    }

    let order = with("customer_id", json!(own));
    let body = json!({"order": order, "total_minor": 37_600, "currency": "CZK"});
    let (status, refused, _) = c.admin(Call::post("/admin/v1/orders", body)).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert_eq!(refused["code"], "idempotency_key_required");
    let (status, created, _) = c.create(&order, 37_600, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let list = format!("/admin/v1/orders?customer_id={own}");
    let (_, list, _) = c.admin(Call::get(&list)).await;
    assert_eq!(list["items"][0]["id"], created["order_id"]);

    c.run("UPDATE platform.domains SET verified_at = NULL")
        .await;
    let (status, _) = c.preview(&c.order("cod")).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "the market is off");
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_email_links_the_legal_pages_the_shop_published(db: PgPool) {
    let c = setup(db).await;
    for (kind, locale, slug) in [
        ("terms", "cs", "nase-podminky"),
        ("withdrawal", "sk", "odstupenie-od-zmluvy"),
    ] {
        publish_legal_page(&c.runtime, c.shop.tenant, kind, locale, slug).await;
    }
    let (status, created, _) = c.create(&c.order("cod"), 37_600, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let email = c.confirmation().await;
    assert!(email.contains("/pages/nase-podminky\n"), "{email}");
    assert!(email.contains("/pages/odstupenie-od-zmluvy\n"), "{email}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unpublished_page_is_linked_in_the_language_of_the_order(db: PgPool) {
    let c = setup(db).await;
    c.run("UPDATE markets SET default_locale = 'sk', locales = '{sk}' WHERE code = 'cz'")
        .await;
    let (status, created, _) = c.create(&c.order("cod"), 37_600, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{created}");
    let email = c.confirmation().await;
    assert!(email.contains("/pages/obchodne-podmienky\n"), "{email}");
    assert!(email.contains("/pages/odstupenie-od-zmluvy\n"), "{email}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_lines_of_one_variant_count_together(db: PgPool) {
    let c = setup(db).await;
    let line = |quantity: i32| json!({"variant_id": c.shop.variants[0], "quantity": quantity});
    let mut order = c.order("cod");
    order["lines"] = json!([line(1), line(1)]);
    let (status, preview) = c.preview(&order).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let total = |b: &Value| b["checkout"]["totals"]["total"]["amount_minor"].clone();
    assert_eq!(total(&preview), 37_600);

    c.stock(1).await;
    let short = json!([{"variant_id": c.shop.variants[0], "requested": 2, "available": 1}]);
    let (status, preview) = c.preview(&order).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    assert_eq!(
        (total(&preview), &preview["short"]),
        (json!(24_700), &short)
    );
    let (status, refused, _) = c.create(&order, 37_600, "k").await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "insufficient_stock");
    let preview = &refused["preview"];
    assert_eq!((total(preview), &preview["short"]), (json!(24_700), &short));

    order["lines"] = json!([line(3), line(-1)]);
    let (status, refused) = c.preview(&order).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{refused}");
    assert_eq!(refused["code"], "invalid_quantity");
}
