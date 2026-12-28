use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::StatusCode;
use commerce::payments::{MethodKind, PaymentMethodInput};
use commerce::shipping::{Carrier, ShippingMethodInput};
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

#[derive(Clone)]
struct Vies {
    answer: Arc<Mutex<Value>>,
    asked: Arc<Mutex<Vec<Value>>>,
    held: Arc<tokio::sync::RwLock<()>>,
}

impl Vies {
    async fn start() -> (Self, commerce::vies::Vies) {
        let vies = Self {
            answer: Arc::new(Mutex::new(json!({"valid": true}))),
            asked: Arc::default(),
            held: Arc::default(),
        };
        let stub = vies.clone();
        let router = axum::Router::new().route(
            "/check-vat-number",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| async move {
                stub.asked.lock().unwrap().push(body);
                drop(stub.held.read().await);
                axum::Json(stub.answer.lock().unwrap().clone())
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let client = commerce::vies::Vies::new(&url.parse().unwrap()).unwrap();
        (vies, client)
    }

    fn answers(&self, answer: Value) {
        *self.answer.lock().unwrap() = answer;
    }

    fn asked(&self) -> Vec<Value> {
        self.asked.lock().unwrap().clone()
    }
}

fn down() -> Value {
    json!({"actionSucceed": false, "errorWrappers": [{"error": "MS_UNAVAILABLE"}]})
}

struct Ctx {
    vies: Vies,
    runtime: PgPool,
    s: api::AppState,
    shop: Shop,
    home: Uuid,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "shop").await;
    let (vies, client) = Vies::start().await;
    let s = api::AppState {
        vies: client,
        ..state(runtime.clone(), &jwks, Duration::from_secs(30))
    };
    let mut c = Ctx {
        vies,
        runtime,
        s,
        shop,
        home: Uuid::nil(),
        _jwks: jwks,
    };
    c.prepare_shop().await;
    c
}

impl Ctx {
    async fn prepare_shop(&mut self) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        self.home = commerce::shipping::create(
            &mut tx,
            "t",
            &ShippingMethodInput {
                market_id: self.shop.sk,
                carrier: Carrier::Ppl,
                name_i18n: [("sk".to_owned(), "PPL".to_owned())].into(),
                description_i18n: Default::default(),
                price_minor: 390,
                free_over_minor: None,
                weight_tiers: vec![],
                cod_allowed: false,
                cod_fee_minor: 0,
                active: true,
                position: 0,
                delivery_days: None,
                counter_recording_confirmed: false,
            },
        )
        .await
        .unwrap()
        .id;
        commerce::payments::configure(
            &mut tx,
            "t",
            &self.s.checkout.payments,
            self.shop.sk,
            MethodKind::Fake,
            &PaymentMethodInput {
                enabled: Some(true),
                name_i18n: Default::default(),
                timeout_minutes: None,
                position: Some(0),
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
}

fn slovak_company() -> Value {
    json!({"registration_number": "50123456", "tax_number": "2120123456",
           "vat_number": "SK2120123456"})
}

impl Ctx {
    async fn call(&self, call: Call<'_>) -> (StatusCode, Value, axum::response::Response) {
        call.header("x-storefront-token", self.shop.token.clone())
            .header("x-market", self.shop.sk.to_string())
            .header("x-shop-origin", self.shop.sk_origin.as_str())
            .header("x-client-ip", "203.0.113.7")
            .send(&self.s)
            .await
    }

    async fn checkout_cart(&self, quantity: i32) -> String {
        let (_, _, res) = self
            .call(Call::post("/storefront/v1/cart", json!({})))
            .await;
        let shop_token = res.headers()["x-cart-token"].to_str().unwrap().to_owned();
        let (status, body, _) = self
            .call(
                Call::post(
                    "/storefront/v1/cart/lines",
                    json!({"variant_id": self.shop.variants[0], "quantity": quantity}),
                )
                .header("x-cart-token", shop_token.clone()),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (_, body, _) = self
            .call(
                Call::post("/storefront/v1/cart/handoff", json!({}))
                    .header("x-cart-token", shop_token),
            )
            .await;
        let (_, body, _) = self
            .call(Call::post(
                "/storefront/v1/checkout/handoff",
                json!({"token": body["token"]}),
            ))
            .await;
        body["cart_token"].as_str().unwrap().to_owned()
    }

    async fn step(&self, cart: &str, path: &str, body: Value) -> (StatusCode, Value) {
        let path = format!("/storefront/v1/checkout/{path}");
        let (status, body, _) = self
            .call(Call::put(&path, body).header("x-cart-token", cart.to_owned()))
            .await;
        (status, body)
    }

    async fn addresses(&self, cart: &str, company: Option<Value>) -> (StatusCode, Value) {
        let mut body = json!({"billing": {"name": "Eva Kováčová", "company": "Vzor s.r.o.",
            "street": "Hlavná 1", "city": "Bratislava", "postal_code": "811 01",
            "country": "SK"}});
        if let Some(company) = company {
            body["company"] = company;
        }
        self.step(cart, "addresses", body).await
    }

    async fn fill(&self, cart: &str, company: Option<Value>) -> Value {
        let (status, body) = self
            .step(cart, "contact", json!({"email": "eva@example.test"}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self.addresses(cart, company).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self
            .step(cart, "shipping", json!({"method_id": self.home}))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, body) = self.step(cart, "payment", json!({"method": "fake"})).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn place(&self, cart: &str, view: &Value, key: &str) -> (StatusCode, Value) {
        let body = json!({
            "version": view["cart"]["version"],
            "total_minor": view["totals"]["total"]["amount_minor"],
            "accept_terms": true,
            "accept_withdrawal": true,
        });
        let (status, body, _) = self
            .call(
                Call::post("/storefront/v1/checkout/place-order", body)
                    .key(key)
                    .header("x-cart-token", cart.to_owned()),
            )
            .await;
        (status, body)
    }

    async fn age_vies_answer(&self, minutes: i64) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        let at = chrono::Utc::now() - chrono::Duration::minutes(minutes);
        sqlx::query("UPDATE carts SET vies_check = vies_check || jsonb_build_object('checked_at', $1::text)")
            .bind(at.to_rfc3339())
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn order(&self, placed: &Value) -> Value {
        let token = placed["confirmation_url"]
            .as_str()
            .unwrap()
            .trim_start_matches("/o/");
        let (status, body, _) = self
            .call(Call::get(&format!("/storefront/v1/orders/{token}")))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_slovak_company_keeps_its_three_numbers_on_the_order(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(1).await;
    let view = c.fill(&cart, Some(slovak_company())).await;
    let (status, placed) = c.place(&cart, &view, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    assert_eq!(
        c.order(&placed).await["company"],
        json!({"country": "SK", "name": "Vzor s.r.o.", "registration_number": "50123456",
               "tax_number": "2120123456", "vat_number": "SK2120123456"})
    );
}

const TAXED: i64 = 3 * 520 + 390;
const EXEMPT: i64 = 1_268 + 317;

#[sqlx::test(migrations = "../../migrations")]
async fn a_confirmed_company_abroad_sees_and_pays_the_price_without_vat(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(3).await;
    let view = c.fill(&cart, Some(slovak_company())).await;
    assert_eq!(
        c.vies.asked(),
        vec![json!({"countryCode": "SK", "vatNumber": "2120123456"})]
    );
    assert_eq!(view["vat_decision"]["treatment"], "intra_eu_exempt");
    assert_eq!(view["totals"]["total"]["amount_minor"], EXEMPT);
    assert_eq!(view["totals"]["vat_total"]["amount_minor"], 0);
    assert_eq!(view["totals"]["shipping"]["amount_minor"], 317);
    assert_eq!(view["shipping_methods"][0]["price"]["amount_minor"], 317);
    assert_eq!(view["cart"]["lines"][0]["total"]["amount_minor"], 1_268);
    assert_eq!(view["cart"]["lines"][0]["unit_price"]["amount_minor"], 423);

    let (status, placed) = c.place(&cart, &view, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    let order = c.order(&placed).await;
    assert_eq!(order["total"]["amount_minor"], EXEMPT);
    assert_eq!(order["vat_total"]["amount_minor"], 0);
    assert_eq!(order["vat_decision"]["reason"], "vat_number_confirmed");
    assert_eq!(order["vat_decision"]["vies"]["status"], "valid");
    assert!(order["vat_decision"]["vies"]["checked_at"].is_string());
    let charged: i64 = {
        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        sqlx::query_scalar("SELECT amount_minor FROM payment_attempts")
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    };
    assert_eq!(charged, EXEMPT);
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_change_the_items_of_an_exempt_order_without_adding_vat(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(3).await;
    let view = c.fill(&cart, Some(slovak_company())).await;
    let (_, placed) = c.place(&cart, &view, "k").await;
    let line = c.order(&placed).await["lines"][0]["id"].clone();
    testkit::staff(&c.runtime, c.shop.tenant, "employee", "staff").await;
    let token = sign(&claims("employee"));
    let url = format!(
        "/admin/v1/orders/{}/edits",
        placed["order_id"].as_str().unwrap()
    );
    let send = async |url: &str, body: Value| {
        let call = Call::post(url, body).token(&token).tenant(c.shop.tenant);
        let (status, body, _) = call.key("edit").send(&c.s).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };
    let changes = json!({"lines": [{"order_line_id": line, "quantity": 2}],
                         "add": [{"variant_id": c.shop.variants[1]}]});
    let shown = send(&format!("{url}/preview"), changes.clone()).await;
    let confirmed = json!({"changes": changes, "confirmation": shown["confirmation"]});
    send(&url, confirmed).await;
    let order = c.order(&placed).await;
    assert_eq!(order["total"]["amount_minor"], 1_651);
    assert_eq!(order["vat_total"]["amount_minor"], 0);
    assert_eq!(order["vat_decision"]["reason"], "vat_number_confirmed");
    assert_eq!(order["lines"][0]["total"]["amount_minor"], 846);
    assert_eq!(order["lines"][1]["total"]["amount_minor"], 488);
    assert_eq!(order["shipping_total"]["amount_minor"], 317);
}

#[sqlx::test(migrations = "../../migrations")]
async fn without_a_confirmed_number_the_order_goes_through_with_vat(db: PgPool) {
    let c = setup(db).await;
    for (answer, reason) in [
        (down(), "vies_unavailable"),
        (json!("nonsense"), "vies_unavailable"),
        (json!({"valid": false}), "vat_number_invalid"),
    ] {
        c.vies.answers(answer);
        let cart = c.checkout_cart(3).await;
        let view = c.fill(&cart, Some(slovak_company())).await;
        assert_eq!(view["totals"]["total"]["amount_minor"], TAXED, "{reason}");
        let (status, placed) = c.place(&cart, &view, "k").await;
        assert_eq!(status, StatusCode::CREATED, "{placed}");
        let order = c.order(&placed).await;
        assert_eq!(order["total"]["amount_minor"], TAXED);
        assert_eq!(order["vat_decision"]["treatment"], "standard");
        assert_eq!(order["vat_decision"]["reason"], reason);
        assert_eq!(order["company"]["vat_number"], "SK2120123456");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_old_answer_with_vies_down_gives_409_once_then_the_order_goes_through_with_vat(
    db: PgPool,
) {
    let c = setup(db).await;
    let cart = c.checkout_cart(3).await;
    let shown = c.fill(&cart, Some(slovak_company())).await;
    c.age_vies_answer(61).await;
    c.vies.answers(down());
    let (status, problem) = c.place(&cart, &shown, "k-1").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(problem["code"], "price_changed");

    let (_, fresh, _) = c
        .call(Call::get("/storefront/v1/checkout").header("x-cart-token", cart.clone()))
        .await;
    assert_eq!(fresh["totals"]["total"]["amount_minor"], TAXED);
    let (status, placed) = c.place(&cart, &fresh, "k-2").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    assert_eq!(c.order(&placed).await["total"]["amount_minor"], TAXED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_fresh_vies_answer_is_reused_when_vies_is_down_at_placement(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(3).await;
    let shown = c.fill(&cart, Some(slovak_company())).await;
    c.age_vies_answer(59).await;
    let (_, view, _) = c
        .call(Call::get("/storefront/v1/checkout").header("x-cart-token", cart.clone()))
        .await;
    let checked_at = view["vat_decision"]["vies"]["checked_at"].clone();
    c.vies.answers(down());
    let (status, placed) = c.place(&cart, &shown, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    let order = c.order(&placed).await;
    assert_eq!(order["total"]["amount_minor"], EXEMPT);
    assert_eq!(order["vat_decision"]["vies"]["checked_at"], checked_at);
    assert_eq!(c.vies.asked().len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn another_vat_number_drops_the_vies_answer(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(3).await;
    c.fill(&cart, Some(slovak_company())).await;
    c.vies.answers(json!({"valid": false}));
    let mut other = slovak_company();
    other["vat_number"] = json!("SK2120999999");
    let (_, view) = c.addresses(&cart, Some(other)).await;
    assert_eq!(view["vat_decision"]["reason"], "vat_number_invalid");
    let (_, view) = c.addresses(&cart, Some(slovak_company())).await;
    assert_eq!(view["vat_decision"]["reason"], "vat_number_invalid");
    assert_eq!(c.vies.asked().len(), 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_private_buyer_checks_out_as_before(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(3).await;
    let view = c.fill(&cart, None).await;
    assert_eq!(view["totals"]["total"]["amount_minor"], TAXED);
    let (status, placed) = c.place(&cart, &view, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    let order = c.order(&placed).await;
    assert_eq!(order["company"], Value::Null);
    assert_eq!(order["vat_decision"]["reason"], "private_buyer");
    assert_eq!(c.vies.asked(), Vec::<Value>::new());
}

#[sqlx::test(migrations = "../../migrations")]
async fn numbers_that_do_not_fit_the_country_are_refused_before_vies(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(1).await;
    for (field, value, code) in [
        ("registration_number", "123", "invalid_registration_number"),
        ("tax_number", "SK2120123456", "invalid_tax_number"),
        ("vat_number", "SK21201/../56", "invalid_vat_number"),
        ("vat_number", "CZ12345678", "invalid_vat_number"),
    ] {
        let mut company = slovak_company();
        company[field] = json!(value);
        let (status, body) = c.addresses(&cart, Some(company)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["code"], code);
    }
    assert_eq!(c.vies.asked(), Vec::<Value>::new());
}

#[sqlx::test(migrations = "../../migrations")]
async fn erasing_a_buyer_removes_the_company_and_keeps_the_vat_decision(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(1).await;
    let view = c.fill(&cart, Some(slovak_company())).await;
    let (status, placed) = c.place(&cart, &view, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");

    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let export = commerce::privacy::access(&mut tx, "t", "eva@example.test")
        .await
        .unwrap();
    assert_eq!(
        export["orders"][0]["company"]["registration_number"],
        "50123456"
    );
    sqlx::query("UPDATE orders SET status = 'delivered'")
        .execute(&mut *tx)
        .await
        .unwrap();
    commerce::privacy::erase(
        &mut tx,
        "t",
        &commerce::privacy::ErasureRequest {
            email: "eva@example.test".into(),
            confirm_email: "eva@example.test".into(),
        },
    )
    .await
    .unwrap();
    let left: (Option<Value>, Option<Value>, Option<Value>, Value) = sqlx::query_as(
        "SELECT o.company, k.company, k.vies_check, o.vat_decision
         FROM orders o JOIN carts k ON k.id = o.cart_id",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    assert_eq!((left.0, left.1, left.2), (None, None, None));
    assert_eq!(left.3["treatment"], "intra_eu_exempt");
}

struct Sold<'a> {
    c: &'a Ctx,
    order: Uuid,
    line: Uuid,
}

impl Ctx {
    async fn sell(&self, company: Option<Value>) -> Sold<'_> {
        self.sell_cart(self.checkout_cart(3).await, company).await
    }

    async fn sell_cart(&self, cart: String, company: Option<Value>) -> Sold<'_> {
        let view = self.fill(&cart, company).await;
        let (status, placed) = self.place(&cart, &view, "k").await;
        assert_eq!(status, StatusCode::CREATED, "{placed}");
        let id = |v: &Value| v.as_str().unwrap().parse::<Uuid>().unwrap();
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        commerce::content::legal::put_entity(
            &mut tx,
            "t",
            &commerce::content::legal::LegalEntity {
                company_name: "Demo s.r.o.".into(),
                company_id: "12345678".into(),
                street: "Dlouhá 1".into(),
                city: "Praha".into(),
                postal_code: "110 00".into(),
                country: "CZ".into(),
                email: "shop@example.test".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        commerce::payments::apply_outcome(
            &mut tx,
            id(&placed["payment"]["attempt_id"]),
            commerce::payments::Outcome::Succeeded,
            "t",
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        commerce::invoicing::cnb::store(
            &self.runtime,
            &commerce::invoicing::cnb::Fixing {
                date: commerce::invoicing::prague::date(chrono::Utc::now()),
                rates: vec![("EUR".into(), 1, 24_305)],
            },
        )
        .await
        .unwrap();
        Sold {
            c: self,
            order: id(&placed["order_id"]),
            line: id(&self.order(&placed).await["lines"][0]["id"]),
        }
    }
}

impl Sold<'_> {
    async fn issue(&self) -> commerce::invoicing::Issued {
        let rates = commerce::invoicing::Rates {
            http: reqwest::Client::new(),
            url: "http://127.0.0.1:1/cnb".into(),
            ecb_url: "http://127.0.0.1:1/ecb".into(),
        };
        let (db, tenant) = (&self.c.runtime, self.c.shop.tenant);
        commerce::invoicing::issue(db, &rates, tenant, self.order, chrono::Utc::now())
            .await
            .unwrap()
    }

    async fn refund(&self, quantity: i32, shipping: bool) -> Option<Uuid> {
        commerce::refunds::refund_order(
            &self.c.runtime,
            &self.c.s.checkout.payments,
            &self.c.s.public_urls,
            self.c.shop.tenant,
            "t",
            self.order,
            None,
            &commerce::refunds::RefundInput {
                lines: vec![commerce::invoicing::document::RefundLine {
                    order_line_id: self.line,
                    quantity,
                }],
                shipping,
                ..Default::default()
            },
        )
        .await
        .unwrap()
        .credit_note_id
    }

    async fn dispatch(&self) {
        let mut tx = platform::db::tenant_tx(&self.c.runtime, self.c.shop.tenant)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO shipments (tenant_id, order_id, carrier, status, shipped_at, created_by)
             VALUES ($1, $2, 'ppl', 'shipped', now(), 't')",
        )
        .bind(self.c.shop.tenant)
        .bind(self.order)
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn document(&self, id: Uuid) -> commerce::invoicing::document::Document {
        let mut tx = platform::db::tenant_tx(&self.c.runtime, self.c.shop.tenant)
            .await
            .unwrap();
        commerce::invoicing::get(&mut tx, id).await.unwrap().1
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_exempt_prepaid_order_is_invoiced_at_dispatch_without_what_was_refunded(db: PgPool) {
    use commerce::invoicing::Issued;
    let c = setup(db).await;
    let sold = c.sell(Some(slovak_company())).await;
    assert_eq!(sold.issue().await, Issued::NotDue);
    assert_eq!(sold.refund(1, false).await, None);
    assert_eq!(sold.issue().await, Issued::NotDue);
    sold.dispatch().await;
    let Issued::New(id) = sold.issue().await else {
        panic!("no invoice at dispatch");
    };
    let invoice = sold.document(id).await;
    assert_eq!(invoice.lines[0].quantity, 2);
    assert_eq!(invoice.totals.gross_minor, EXEMPT - 422);
    assert_eq!(invoice.totals.vat_minor, 0);
    assert_eq!(invoice.vat_country, None);
    assert_eq!(
        invoice.taxable_supply_date,
        commerce::invoicing::prague::date(chrono::Utc::now())
    );

    let note = sold.refund(1, false).await.expect("a credit note");
    let note = sold.document(note).await;
    assert_eq!(note.totals.gross_minor, -423);
    assert_eq!(note.totals.vat_minor, 0);
    assert_eq!(note.vat_treatment, invoice.vat_treatment);
    assert_eq!(note.customer, invoice.customer);
    sold.assert_documents_match_the_money().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_exempt_order_refunded_in_full_before_dispatch_gets_no_invoice(db: PgPool) {
    let c = setup(db).await;
    let sold = c.sell(Some(slovak_company())).await;
    assert_eq!(sold.refund(3, true).await, None);
    assert_eq!(sold.issue().await, commerce::invoicing::Issued::NotDue);
    sold.dispatch().await;
    assert_eq!(sold.issue().await, commerce::invoicing::Issued::NotDue);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_taxed_prepaid_order_is_still_invoiced_on_payment(db: PgPool) {
    let c = setup(db).await;
    let sold = c.sell(None).await;
    let commerce::invoicing::Issued::New(id) = sold.issue().await else {
        panic!("no invoice on payment");
    };
    assert_eq!(sold.document(id).await.totals.gross_minor, TAXED);
}

#[sqlx::test(migrations = "../../migrations")]
async fn another_shipping_country_drops_the_vies_answer(db: PgPool) {
    let c = setup(db).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE markets SET country_codes = '{SK,PL}' WHERE id = $1")
        .bind(c.shop.sk)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let cart = c.checkout_cart(3).await;
    c.fill(&cart, Some(slovak_company())).await;
    c.vies.answers(down());
    let billing = json!({"name": "Eva Kováčová", "company": "Vzor s.r.o.", "street": "Hlavná 1",
        "city": "Bratislava", "postal_code": "811 01", "country": "SK"});
    let mut shipping = billing.clone();
    shipping["country"] = json!("PL");
    let (status, view) = c
        .step(
            &cart,
            "addresses",
            json!({"billing": billing, "shipping": shipping, "company": slovak_company()}),
        )
        .await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["vat_decision"]["reason"], "vies_unavailable");
    assert_eq!(c.vies.asked().len(), 2);
}

async fn serve(router: axum::Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    url
}

impl Ctx {
    async fn with_packeta(mut self, answer: Value) -> (Self, Uuid) {
        let url = serve(axum::Router::new().route(
            "/validate",
            axum::routing::post(move || async move {
                if answer.is_null() {
                    return Err(StatusCode::INTERNAL_SERVER_ERROR);
                }
                Ok(axum::Json(answer))
            }),
        ))
        .await;
        self.s.carriers = Some(
            commerce::carriers::Carriers::new(
                "http://127.0.0.1:1".into(),
                format!("{url}/validate"),
                "http://127.0.0.1:1".into(),
                "http://127.0.0.1:1".into(),
                "http://127.0.0.1:1".into(),
                "http://127.0.0.1:1".into(),
                None,
            )
            .unwrap(),
        );
        self.s.checkout = Arc::new(commerce::checkout::Settings {
            packeta: Some(commerce::checkout::PacketaWidget {
                script_url: "http://widget.test/library.js".into(),
                api_key: "0123456789abcdef".into(),
            }),
            ..(*self.s.checkout).clone()
        });
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        let pickup = commerce::shipping::create(
            &mut tx,
            "t",
            &ShippingMethodInput {
                market_id: self.shop.sk,
                carrier: Carrier::PacketaPickup,
                name_i18n: [("sk".to_owned(), "Packeta".to_owned())].into(),
                description_i18n: Default::default(),
                price_minor: 390,
                free_over_minor: None,
                weight_tiers: vec![],
                cod_allowed: false,
                cod_fee_minor: 0,
                active: true,
                position: 1,
                delivery_days: None,
                counter_recording_confirmed: false,
            },
        )
        .await
        .unwrap()
        .id;
        tx.commit().await.unwrap();
        (self, pickup)
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_pickup_point_is_exempt_only_when_packeta_confirms_its_country(db: PgPool) {
    let c = setup(db).await;
    let at = |country: &str| json!({"isValid": true, "point": {"address": {"country": country}}});
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    commerce::inventory::adjust(
        &mut tx,
        "t",
        c.shop.variants[0],
        "more",
        &commerce::inventory::Adjustment {
            delta: Some(10),
            on_hand: None,
            note: None,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let mut c = c;
    for (answer, reason, total) in [
        (at("sk"), "vat_number_confirmed", EXEMPT),
        (at("cz"), "delivery_country_unconfirmed", TAXED),
        (Value::Null, "delivery_country_unconfirmed", TAXED),
        (
            json!({"isValid": true}),
            "delivery_country_unconfirmed",
            TAXED,
        ),
    ] {
        let pickup;
        (c, pickup) = c.with_packeta(answer.clone()).await;
        let cart = c.checkout_cart(3).await;
        c.fill(&cart, Some(slovak_company())).await;
        let (status, view) = c
            .step(
                &cart,
                "shipping",
                json!({"method_id": pickup, "pickup_point": {"id": "4101", "name": "Z-BOX",
                       "street": "Obchodná 1", "city": "Bratislava", "zip": "811 06",
                       "country": "SK"}}),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["vat_decision"]["reason"], reason, "{answer}");
        assert_eq!(view["totals"]["total"]["amount_minor"], total);
        let (status, placed) = c.place(&cart, &view, "k").await;
        assert_eq!(status, StatusCode::CREATED, "{placed}");
        assert_eq!(c.order(&placed).await["vat_decision"]["reason"], reason);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_cannot_send_an_exempt_order_to_another_country(db: PgPool) {
    let c = setup(db).await;
    let sold = c.sell(Some(slovak_company())).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE markets SET country_codes = '{SK,CZ}'")
        .execute(&mut *tx)
        .await
        .unwrap();
    let domestic = commerce::checkout::CheckoutAddress {
        name: "Eva Kováčová".into(),
        company: None,
        street: "Dlouhá 1".into(),
        city: "Praha".into(),
        postal_code: "110 00".into(),
        country: "CZ".into(),
        phone: None,
    };
    let refused =
        commerce::fulfillment::update_shipping_address(&mut tx, "t", sold.order, &domestic)
            .await
            .unwrap_err();
    assert_eq!(refused.code(), "country_change_not_allowed");
}

#[derive(Clone, Default)]
struct Card {
    /// What Stripe answers to a payout; empty while Stripe is down.
    answer: Arc<Mutex<String>>,
    payouts: Arc<Mutex<usize>>,
    held: Arc<tokio::sync::RwLock<()>>,
}

impl Card {
    fn answers(&self, status: &str) {
        *self.answer.lock().unwrap() = status.into();
    }

    async fn start(&self) -> String {
        let card = self.clone();
        serve(axum::Router::new().route(
            "/v1/refunds",
            axum::routing::get(async || axum::Json(json!({"data": [], "has_more": false}))).post(
                move || async move {
                    let status = card.answer.lock().unwrap().clone();
                    if status.is_empty() {
                        return Err(StatusCode::INTERNAL_SERVER_ERROR);
                    }
                    let n = {
                        let mut payouts = card.payouts.lock().unwrap();
                        *payouts += 1;
                        *payouts
                    };
                    drop(card.held.read().await);
                    Ok(axum::Json(
                        json!({"id": format!("re_{n}"), "status": status}),
                    ))
                },
            ),
        ))
        .await
    }
}

impl Ctx {
    async fn with_card_payouts(mut self) -> (Self, Card) {
        let card = Card::default();
        let api_url = card.start().await;
        self.s.checkout = Arc::new(commerce::checkout::Settings {
            payments: commerce::payments::Payments {
                stripe: Some(commerce::payments::stripe::Stripe::new(
                    &platform::config::StripeConfig {
                        mode: platform::config::StripeMode::Simulator,
                        api_url: api_url.parse().unwrap(),
                        secret_key: "sk_test_x".into(),
                        publishable_key: None,
                        webhook_secret: "whsec_test_0123456789".into(),
                    },
                    reqwest::Client::new(),
                )),
                ..self.s.checkout.payments.clone()
            },
            ..(*self.s.checkout).clone()
        });
        testkit::staff(&self.runtime, self.shop.tenant, "owner", "owner").await;
        (self, card)
    }
}

impl Sold<'_> {
    async fn paid_by_card(&self) {
        let mut tx = platform::db::tenant_tx(&self.c.runtime, self.c.shop.tenant)
            .await
            .unwrap();
        sqlx::query("INSERT INTO stripe_accounts (tenant_id, account_id, livemode) VALUES ($1, 'acct_1', false)")
            .bind(self.c.shop.tenant)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("UPDATE payment_attempts SET method = 'stripe', provider_ref = 'pi_1'")
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn staff_refunds_one(&self) -> (StatusCode, Value) {
        let token = sign(&claims("owner"));
        let (status, body, _) = Call::post(
            &format!("/admin/v1/orders/{}/refunds", self.order),
            json!({"lines": [{"order_line_id": self.line, "quantity": 1}]}),
        )
        .token(&token)
        .tenant(self.c.shop.tenant)
        .send(&self.c.s)
        .await;
        (status, body)
    }

    async fn refund_job_runs(&self) {
        let mut tx = platform::db::tenant_tx(&self.c.runtime, self.c.shop.tenant)
            .await
            .unwrap();
        let refund: Uuid = sqlx::query_scalar("SELECT id FROM refunds")
            .fetch_one(&mut *tx)
            .await
            .unwrap();
        drop(tx);
        commerce::refunds::resume(
            &self.c.runtime,
            &self.c.s.checkout.payments,
            &self.c.s.public_urls,
            self.c.shop.tenant,
            refund,
        )
        .await
        .unwrap();
    }

    async fn stripe_settles(&self, status: &str) {
        let mut tx = platform::db::tenant_tx(&self.c.runtime, self.c.shop.tenant)
            .await
            .unwrap();
        sqlx::query("UPDATE refunds SET status = $1")
            .bind(status)
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn dispatched_and_invoiced(&self) -> i64 {
        self.dispatch().await;
        let commerce::invoicing::Issued::New(id) = self.issue().await else {
            panic!("no invoice at dispatch");
        };
        self.document(id).await.totals.gross_minor
    }

    async fn credit_notes(&self) -> i64 {
        let mut tx = platform::db::tenant_tx(&self.c.runtime, self.c.shop.tenant)
            .await
            .unwrap();
        sqlx::query_scalar("SELECT count(*) FROM invoices WHERE kind = 'credit_note'")
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }

    async fn assert_documents_match_the_money(&self) {
        let mut tx = platform::db::tenant_tx(&self.c.runtime, self.c.shop.tenant)
            .await
            .unwrap();
        let (documented, kept): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT coalesce(sum(total_minor), 0)::bigint FROM invoices),
                    (SELECT total_minor FROM orders)
                    - (SELECT coalesce(sum(amount_minor), 0)::bigint FROM refunds
                       WHERE status = 'succeeded')",
        )
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(documented, kept);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_stripe_accepted_answers_success_and_pays_once(db: PgPool) {
    let (c, card) = setup(db).await.with_card_payouts().await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.paid_by_card().await;
    card.answers("pending");
    let (status, body) = sold.staff_refunds_one().await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["refund"]["status"], "pending", "{body}");
    assert_eq!(*card.payouts.lock().unwrap(), 1);
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let refunds: i64 = sqlx::query_scalar("SELECT count(*) FROM refunds")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(refunds, 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_accepted_before_dispatch_is_left_out_of_the_invoice(db: PgPool) {
    let (c, card) = setup(db).await.with_card_payouts().await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.paid_by_card().await;
    card.answers("pending");
    assert_eq!(sold.staff_refunds_one().await.0, StatusCode::CREATED);
    assert_eq!(sold.dispatched_and_invoiced().await, EXEMPT - 422);
    sold.stripe_settles("succeeded").await;
    sold.refund_job_runs().await;
    assert_eq!(sold.credit_notes().await, 0);
    sold.assert_documents_match_the_money().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_accepted_only_after_dispatch_is_credited_once(db: PgPool) {
    let (c, card) = setup(db).await.with_card_payouts().await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.paid_by_card().await;
    let (status, _) = sold.staff_refunds_one().await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(sold.dispatched_and_invoiced().await, EXEMPT);
    card.answers("succeeded");
    sold.refund_job_runs().await;
    sold.refund_job_runs().await;
    assert_eq!(sold.credit_notes().await, 1);
    sold.assert_documents_match_the_money().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_that_failed_before_dispatch_stays_on_the_invoice(db: PgPool) {
    let (c, card) = setup(db).await.with_card_payouts().await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.paid_by_card().await;
    card.answers("pending");
    assert_eq!(sold.staff_refunds_one().await.0, StatusCode::CREATED);
    sold.stripe_settles("failed").await;
    assert_eq!(sold.dispatched_and_invoiced().await, EXEMPT);
    assert_eq!(sold.credit_notes().await, 0);
    sold.assert_documents_match_the_money().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_that_fails_after_dispatch_is_made_again_without_a_credit_note(db: PgPool) {
    let (c, card) = setup(db).await.with_card_payouts().await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.paid_by_card().await;
    card.answers("pending");
    assert_eq!(sold.staff_refunds_one().await.0, StatusCode::CREATED);
    assert_eq!(sold.dispatched_and_invoiced().await, EXEMPT - 422);
    sold.stripe_settles("failed").await;
    card.answers("succeeded");
    assert_eq!(sold.staff_refunds_one().await.0, StatusCode::CREATED);
    assert_eq!(sold.credit_notes().await, 0);
    sold.assert_documents_match_the_money().await;
    assert_eq!(sold.staff_refunds_one().await.0, StatusCode::CREATED);
    assert_eq!(sold.credit_notes().await, 1);
    sold.assert_documents_match_the_money().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_accepted_while_the_invoice_waits_for_a_rate_is_left_out_of_it(db: PgPool) {
    let (c, card) = setup(db).await.with_card_payouts().await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.paid_by_card().await;
    let (status, _) = sold.staff_refunds_one().await;
    assert_eq!(status, StatusCode::CREATED);
    sold.dispatch().await;
    card.answers("succeeded");
    sold.refund_job_runs().await;
    let commerce::invoicing::Issued::New(id) = sold.issue().await else {
        panic!("no invoice once the rate is there");
    };
    assert_eq!(sold.document(id).await.totals.gross_minor, EXEMPT - 422);
    assert_eq!(sold.credit_notes().await, 0);
    sold.assert_documents_match_the_money().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_stripe_accepted_answers_success_when_the_parcel_leaves_meanwhile(db: PgPool) {
    let (c, card) = setup(db).await.with_card_payouts().await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.paid_by_card().await;
    card.answers("succeeded");
    let answering = card.held.write().await;
    let ((status, body), ()) = tokio::join!(sold.staff_refunds_one(), async {
        while *card.payouts.lock().unwrap() == 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        sold.dispatch().await;
        drop(answering);
    });
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["refund"]["status"], "succeeded");
    assert!(matches!(
        sold.issue().await,
        commerce::invoicing::Issued::New(_)
    ));
    assert_eq!(sold.credit_notes().await, 0);
    sold.assert_documents_match_the_money().await;
}

impl Sold<'_> {
    async fn owner_sends(&self, path: &str, body: Value) -> Value {
        let key = commerce::id::new_id().to_string();
        let call = Call::post(path, body).key(&key).tenant(self.c.shop.tenant);
        let (status, body, _) = call.token(&sign(&claims("owner"))).send(&self.c.s).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    }

    async fn owner_changes(&self, changes: Value) -> Value {
        let url = format!("/admin/v1/orders/{}/edits", self.order);
        let shown = self
            .owner_sends(&format!("{url}/preview"), changes.clone())
            .await;
        let confirmed = json!({"changes": changes, "confirmation": shown["confirmation"]});
        assert_eq!(self.owner_sends(&url, confirmed).await, shown);
        shown
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_in_euros_credits_at_the_old_rate_and_invoices_at_todays(db: PgPool) {
    let (c, card) = setup(db).await.with_card_payouts().await;
    let sold = c.sell(None).await;
    sold.paid_by_card().await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE payment_attempts SET completed_at = now() - interval '3 days'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let paid_on = commerce::invoicing::prague::date(chrono::Utc::now() - chrono::Duration::days(3));
    let fixing = commerce::invoicing::cnb::Fixing {
        date: paid_on,
        rates: vec![("EUR".into(), 1, 25_000)],
    };
    commerce::invoicing::cnb::store(&c.runtime, &fixing)
        .await
        .unwrap();
    let commerce::invoicing::Issued::New(first) = sold.issue().await else {
        panic!("no invoice on payment");
    };
    let issued = sold.document(first).await;
    assert_eq!(issued.czk_recap.as_ref().unwrap().rate.rate_milli, 25_000);

    card.answers("succeeded");
    sold.owner_changes(
        json!({"lines": [{"order_line_id": sold.line, "quantity": 1}],
                               "add": [{"variant_id": c.shop.variants[1]}]}),
    )
    .await;
    let commerce::invoicing::Issued::New(added) = sold.issue().await else {
        panic!("no invoice for the added item");
    };
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let note: Uuid = sqlx::query_scalar("SELECT id FROM invoices WHERE kind = 'credit_note'")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let (note, added) = (sold.document(note).await, sold.document(added).await);
    let rate =
        |d: &commerce::invoicing::document::Document| d.czk_recap.as_ref().unwrap().rate.rate_milli;
    assert_eq!((rate(&note), rate(&added)), (25_000, 24_305));
    assert_eq!(note.totals.gross_minor, -1_040);
    assert_eq!(added.totals.gross_minor, 600);
    assert_eq!(sold.document(first).await, issued);
}

impl Ctx {
    async fn distance_sales(&self, mode: commerce::tax::DistanceSalesMode) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        let input = commerce::tax::TaxProfileInput {
            establishment_country: "CZ".into(),
            vat_payer: true,
            vat_id: Some("CZ12345678".into()),
            sk_ic_dph: None,
            distance_sales_mode: mode,
            confirm_origin_threshold: true,
            cash_rounding_in_vat_base: false,
        };
        commerce::tax::upsert(&mut tx, "t", &input).await.unwrap();
        tx.commit().await.unwrap();
    }

    async fn vat_country(&self, order: Uuid) -> Option<String> {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query_scalar("SELECT vat_decision->>'country' FROM orders WHERE id = $1")
            .bind(order)
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_document_keeps_the_country_whose_vat_the_pieces_were_sold_with(db: PgPool) {
    use commerce::invoicing::Issued;
    use commerce::tax::DistanceSalesMode::{Destination, OriginThreshold};
    let (c, card) = setup(db).await.with_card_payouts().await;
    c.distance_sales(OriginThreshold).await;
    let sold = c.sell(None).await;
    sold.paid_by_card().await;
    c.distance_sales(Destination).await;
    let Issued::New(first) = sold.issue().await else {
        panic!("no invoice on payment");
    };
    card.answers("succeeded");
    sold.owner_changes(
        json!({"lines": [{"order_line_id": sold.line, "quantity": 1}],
                               "add": [{"variant_id": c.shop.variants[1]}]}),
    )
    .await;
    let Issued::New(added) = sold.issue().await else {
        panic!("no invoice for the added item");
    };
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let note: Uuid = sqlx::query_scalar("SELECT id FROM invoices WHERE kind = 'credit_note'")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let mut kept = Vec::new();
    for id in [first, note, added] {
        let doc = sold.document(id).await;
        kept.push((doc.vat_country, doc.vat_recap[0].rate.to_string()));
    }
    let vat = |country: &str, rate: &str| (Some(country.to_owned()), rate.to_owned());
    assert_eq!(kept, [vat("CZ", "21"), vat("CZ", "21"), vat("SK", "23")]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unpaid_order_takes_no_item_with_the_vat_of_another_country(db: PgPool) {
    use commerce::tax::DistanceSalesMode::{Destination, OriginThreshold};
    let (c, _) = setup(db).await.with_card_payouts().await;
    c.distance_sales(OriginThreshold).await;
    let cart = c.checkout_cart(3).await;
    let view = c.fill(&cart, None).await;
    let (status, placed) = c.place(&cart, &view, "k").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let (order, line): (Uuid, Uuid) = sqlx::query_as("SELECT order_id, id FROM order_lines")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    let placed = Sold { c: &c, order, line };
    let add = json!({"add": [{"variant_id": c.shop.variants[1]}]});
    placed.owner_changes(add.clone()).await;
    assert_eq!(c.vat_country(order).await.as_deref(), Some("CZ"));
    c.distance_sales(Destination).await;
    let preview = format!("/admin/v1/orders/{order}/edits/preview");
    let call = Call::post(&preview, add).tenant(c.shop.tenant);
    let (status, refused, _) = call.token(&sign(&claims("owner"))).send(&c.s).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    assert_eq!(refused["code"], "vat_country_changed");
    let fewer = json!({"lines": [{"order_line_id": line, "quantity": 1}]});
    placed.owner_changes(fewer).await;
    assert_eq!(c.vat_country(order).await.as_deref(), Some("CZ"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_exempt_paid_order_loses_an_item_and_is_invoiced_for_the_rest(db: PgPool) {
    let (c, card) = setup(db).await.with_card_payouts().await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.paid_by_card().await;
    card.answers("failed");
    let shown = sold
        .owner_changes(json!({"lines": [{"order_line_id": sold.line, "quantity": 2}]}))
        .await;
    assert_eq!(shown["refund"]["amount_minor"], 422);
    assert_eq!(shown["documents"], json!([]));

    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let refund: Uuid = sqlx::query_scalar("SELECT id FROM refunds WHERE status = 'failed'")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    card.answers("succeeded");
    let retry = format!("/admin/v1/refunds/{refund}/retry");
    let again = sold.owner_sends(&retry, json!({})).await;
    assert_eq!(again["amount_minor"], 422);
    assert_eq!(sold.dispatched_and_invoiced().await, EXEMPT - 422);
    assert_eq!(sold.credit_notes().await, 0);
}

impl Ctx {
    async fn revoke_capability_while_vies_answers(&self, asked: usize) {
        while self.vies.asked().len() < asked {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query(
            "UPDATE carts SET checkout_token_hash = sha256('another') WHERE company IS NOT NULL",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn stored_vies_status(&self) -> Option<String> {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        sqlx::query_scalar("SELECT vies_check->>'status' FROM carts WHERE company IS NOT NULL")
            .fetch_one(&mut *tx)
            .await
            .unwrap()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_capability_revoked_while_vies_answers_reads_and_writes_nothing(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(3).await;
    let hold = c.vies.held.clone().write_owned().await;
    let ((status, body), ()) = tokio::join!(c.addresses(&cart, Some(slovak_company())), async {
        c.revoke_capability_while_vies_answers(1).await;
        drop(hold);
    });
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(!body.to_string().contains("50123456"));
    assert_eq!(c.stored_vies_status().await, None);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_capability_revoked_during_the_check_at_placement_places_nothing(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(3).await;
    let view = c.fill(&cart, Some(slovak_company())).await;
    c.age_vies_answer(61).await;
    c.vies.answers(down());
    let hold = c.vies.held.clone().write_owned().await;
    let ((status, body), ()) = tokio::join!(c.place(&cart, &view, "k"), async {
        c.revoke_capability_while_vies_answers(2).await;
        drop(hold);
    });
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(c.stored_vies_status().await.as_deref(), Some("valid"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_scripted_submit_after_a_409_goes_through_with_vies_back_up(db: PgPool) {
    let c = setup(db).await;
    let cart = c.checkout_cart(3).await;
    let shown = c.fill(&cart, Some(slovak_company())).await;
    c.age_vies_answer(61).await;
    c.vies.answers(down());
    let (status, _) = c.place(&cart, &shown, "k-1").await;
    assert_eq!(status, StatusCode::CONFLICT);

    c.vies.answers(json!({"valid": true}));
    let (status, _) = c
        .step(&cart, "contact", json!({"email": "eva@example.test"}))
        .await;
    assert_eq!(status, StatusCode::OK);
    let (status, view) = c.addresses(&cart, Some(slovak_company())).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["totals"]["total"]["amount_minor"], TAXED);
    let (status, placed) = c.place(&cart, &view, "k-2").await;
    assert_eq!(status, StatusCode::CREATED, "{placed}");
    assert_eq!(c.order(&placed).await["total"]["amount_minor"], TAXED);
}

impl Ctx {
    async fn seller_moves_to_slovakia(&self, dic: Option<&str>) {
        testkit::staff(&self.runtime, self.shop.tenant, "owner", "owner").await;
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        commerce::tax::upsert(
            &mut tx,
            "t",
            &commerce::tax::TaxProfileInput {
                establishment_country: "SK".into(),
                vat_payer: true,
                vat_id: dic.map(Into::into),
                sk_ic_dph: Some("SK2020999999".into()),
                distance_sales_mode: commerce::tax::DistanceSalesMode::Destination,
                confirm_origin_threshold: false,
                cash_rounding_in_vat_base: false,
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn legal_entity_is_slovak(&self) {
        let mut tx = platform::db::tenant_tx(&self.runtime, self.shop.tenant)
            .await
            .unwrap();
        commerce::content::legal::put_entity(
            &mut tx,
            "t",
            &commerce::content::legal::LegalEntity {
                company_name: "Obchod & syn s.r.o.".into(),
                company_id: "36 123 456".into(),
                street: "Obchodná 1".into(),
                city: "Bratislava".into(),
                postal_code: "811 06".into(),
                country: "SK".into(),
                email: "shop@example.test".into(),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }

    async fn staff(&self, path: &str) -> (StatusCode, String, axum::response::Response) {
        Call::get(path)
            .token(&sign(&claims("owner")))
            .tenant(self.shop.tenant)
            .send_text(&self.s)
            .await
    }
}

impl Sold<'_> {
    async fn invoiced_by_a_slovak_seller(&self) {
        self.c.legal_entity_is_slovak().await;
        assert!(matches!(
            self.issue().await,
            commerce::invoicing::Issued::New(_)
        ));
    }

    async fn documents(&self) -> Vec<Value> {
        let path = format!("/admin/v1/orders/{}", self.order);
        let (status, body, _) = self.c.staff(&path).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let body: Value = serde_json::from_str(&body).unwrap();
        body["invoices"].as_array().unwrap().clone()
    }

    async fn e_invoice(&self, document: &Value) -> (StatusCode, String, axum::response::Response) {
        let id = document["id"].as_str().unwrap();
        self.c
            .staff(&format!("/admin/v1/invoices/{id}/e-invoice"))
            .await
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_download_the_e_invoice_and_its_credit_note_of_a_slovak_company(db: PgPool) {
    let c = setup(db).await;
    c.seller_moves_to_slovakia(Some("2020999999")).await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.invoiced_by_a_slovak_seller().await;
    assert!(sold.refund(1, false).await.is_some());

    let documents = sold.documents().await;
    assert_eq!(documents.len(), 2);
    for document in &documents {
        assert_eq!(document["e_invoice"], json!({"missing": []}), "{document}");
    }
    let (status, invoice, res) = sold.e_invoice(&documents[0]).await;
    assert_eq!(status, StatusCode::OK, "{invoice}");
    assert_eq!(res.headers()["content-type"], "application/xml");
    let number = documents[0]["number"].as_str().unwrap();
    assert_eq!(
        res.headers()["content-disposition"],
        format!("attachment; filename=\"{number}.xml\"")
    );
    assert!(invoice.contains("<cbc:TaxInclusiveAmount currencyID=\"EUR\">19.50<"));
    assert!(invoice.contains("Obchod &amp; syn s.r.o."));

    let (status, note, _) = sold.e_invoice(&documents[1]).await;
    assert_eq!(status, StatusCode::OK, "{note}");
    assert!(note.contains(&format!("<cbc:ID>{number}</cbc:ID>")));
    assert!(note.contains("<cbc:TaxInclusiveAmount currencyID=\"EUR\">5.20<"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_slovak_sale_in_koruna_waits_for_the_ecb_rate_and_states_the_vat_in_euros(db: PgPool) {
    use commerce::invoicing::{Issued, prague};
    let c = setup(db).await;
    c.seller_moves_to_slovakia(Some("2020999999")).await;
    let sold = c.sell(Some(slovak_company())).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    sqlx::query("UPDATE orders SET currency = 'CZK'")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    c.legal_entity_is_slovak().await;
    assert_eq!(sold.issue().await, Issued::RateUnavailable);
    assert!(sold.documents().await.is_empty());

    let yesterday = prague::date(chrono::Utc::now()).pred_opt().unwrap();
    sqlx::query(
        "INSERT INTO platform.ecb_rates (currency, fixing_date, rate_micro)
         VALUES ('CZK', $1, 24493000)",
    )
    .bind(yesterday)
    .execute(&c.runtime)
    .await
    .unwrap();
    let Issued::New(invoice) = sold.issue().await else {
        panic!("no invoice");
    };
    let note = sold.refund(1, false).await.unwrap();
    for id in [invoice, note] {
        let doc = sold.document(id).await;
        let eur = doc.eur_recap.unwrap();
        assert_eq!(
            (eur.rate.fixing_date, eur.rate.rate_micro),
            (yesterday, 24_493_000)
        );
    }
    for document in sold.documents().await {
        assert_eq!(document["e_invoice"], json!({"missing": []}), "{document}");
        let (status, xml, _) = sold.e_invoice(&document).await;
        assert_eq!(status, StatusCode::OK, "{xml}");
        assert!(xml.contains("<cbc:TaxCurrencyCode>EUR<"), "{xml}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_e_invoice_without_the_sellers_dic_is_refused_and_says_so(db: PgPool) {
    let c = setup(db).await;
    c.seller_moves_to_slovakia(None).await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.invoiced_by_a_slovak_seller().await;
    let documents = sold.documents().await;
    assert_eq!(
        documents[0]["e_invoice"],
        json!({"missing": ["supplier_tax_id"]})
    );
    let (status, body, _) = sold.e_invoice(&documents[0]).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body.contains("e_invoice_incomplete"), "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_private_buyers_invoice_has_no_e_invoice(db: PgPool) {
    let c = setup(db).await;
    c.seller_moves_to_slovakia(Some("2020999999")).await;
    let sold = c.sell(None).await;
    sold.invoiced_by_a_slovak_seller().await;
    let documents = sold.documents().await;
    assert_eq!(documents[0]["e_invoice"], Value::Null);
    let (status, _, _) = sold.e_invoice(&documents[0]).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_order_taken_by_staff_equals_the_same_order_from_checkout(db: PgPool) {
    let c = setup(db).await;
    testkit::staff(&c.runtime, c.shop.tenant, "employee", "staff").await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let account =
        serde_json::from_value(json!({"iban": "SK3112000000198742637541", "account_name": "Vzor"}))
            .unwrap();
    commerce::payments::bank::configure_account(&mut tx, "t", None, c.shop.sk, &account)
        .await
        .unwrap();
    commerce::payments::configure(
        &mut tx,
        "t",
        &c.s.checkout.payments,
        c.shop.sk,
        MethodKind::BankTransfer,
        &PaymentMethodInput {
            enabled: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let billing = json!({"name": "Eva Kováčová", "company": "Vzor s.r.o.", "street": "Hlavná 1",
                         "city": "Bratislava", "postal_code": "811 01", "country": "SK"});
    for (answer, treatment) in [
        (json!({"valid": true}), "intra_eu_exempt"),
        (down(), "standard"),
    ] {
        c.vies.answers(answer);
        let cart = c.checkout_cart(2).await;
        c.fill(&cart, Some(slovak_company())).await;
        let (_, view) = c
            .step(&cart, "payment", json!({"method": "bank_transfer"}))
            .await;
        let (status, body) = c.place(&cart, &view, "checkout").await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let body = json!({
            "order": {
                "market_id": c.shop.sk,
                "lines": [{"variant_id": c.shop.variants[0], "quantity": 2}],
                "contact": {"email": "eva@example.test"},
                "addresses": {"billing": billing, "company": slovak_company()},
                "shipping": {"method_id": c.home},
                "payment": {"method": "bank_transfer"},
            },
            "total_minor": view["totals"]["total"]["amount_minor"],
            "currency": "EUR",
        });
        let (status, body, _) = Call::post("/admin/v1/orders", body)
            .key(treatment)
            .token(&sign(&claims("employee")))
            .tenant(c.shop.tenant)
            .send(&c.s)
            .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");

        let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
            .await
            .unwrap();
        let orders: Vec<Value> = sqlx::query_scalar(
            "SELECT jsonb_build_object(
                 'order', (to_jsonb(o)
                     - '{id,number,cart_id,placed_at,updated_at,payment_expires_at}'::text[])
                     #- '{vat_decision,vies,checked_at}'::text[],
                 'lines', (SELECT jsonb_agg(to_jsonb(l) - '{id,order_id}'::text[] ORDER BY position)
                           FROM order_lines l WHERE l.order_id = o.id),
                 'charges', (SELECT jsonb_agg(to_jsonb(h) - 'order_id' ORDER BY kind)
                             FROM order_charges h WHERE h.order_id = o.id),
                 'addresses', (SELECT jsonb_agg(to_jsonb(a) - 'order_id' ORDER BY kind)
                               FROM order_addresses a WHERE a.order_id = o.id),
                 'stock', (SELECT jsonb_agg(jsonb_build_array(m.kind, m.variant_id, m.quantity))
                           FROM stock_movements m WHERE m.ref_id = o.id::text))
             FROM orders o ORDER BY number DESC LIMIT 2",
        )
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        assert_eq!(orders[0], orders[1]);
        assert_eq!(orders[0]["order"]["vat_decision"]["treatment"], treatment);
        assert_ne!(orders[0]["stock"], Value::Null);
    }
}

async fn services_that_count_open_transactions(db: PgPool) -> (String, Arc<Mutex<Vec<i64>>>) {
    let open: Arc<Mutex<Vec<i64>>> = Arc::default();
    let answer = |body: Value| {
        let (db, open) = (db.clone(), open.clone());
        axum::routing::post(move || async move {
            let held = sqlx::query_scalar(
                "SELECT count(*) FROM pg_stat_activity
                 WHERE datname = current_database() AND xact_start IS NOT NULL
                   AND pid <> pg_backend_pid()",
            )
            .fetch_one(&db)
            .await
            .unwrap();
            open.lock().unwrap().push(held);
            axum::Json(body)
        })
    };
    let router = axum::Router::new()
        .route(
            "/validate",
            answer(json!({"isValid": true, "point": {"address": {"country": "sk"}}})),
        )
        .route("/check-vat-number", answer(json!({"valid": true})));
    (serve(router).await, open)
}

#[sqlx::test(migrations = "../../migrations")]
async fn no_transaction_waits_for_packeta_or_vies_while_staff_take_an_order(db: PgPool) {
    let (mut c, pickup) = setup(db.clone()).await.with_packeta(Value::Null).await;
    let (url, open) = services_that_count_open_transactions(db).await;
    c.s.vies = commerce::vies::Vies::new(&url.parse().unwrap()).unwrap();
    c.s.carriers = Some(
        commerce::carriers::Carriers::new(
            "http://127.0.0.1:1".into(),
            format!("{url}/validate"),
            "http://127.0.0.1:1".into(),
            "http://127.0.0.1:1".into(),
            "http://127.0.0.1:1".into(),
            "http://127.0.0.1:1".into(),
            None,
        )
        .unwrap(),
    );
    let held = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    c.s.vies.check("SK2120123456").await;
    held.rollback().await.unwrap();
    assert_eq!(*open.lock().unwrap(), [1], "an open transaction is noticed");
    testkit::staff(&c.runtime, c.shop.tenant, "employee", "staff").await;
    let order = json!({
        "market_id": c.shop.sk,
        "lines": [{"variant_id": c.shop.variants[0], "quantity": 2}],
        "contact": {"email": "eva@example.test"},
        "addresses": {"billing": {"name": "Eva", "company": "Vzor s.r.o.", "street": "Hlavná 1",
            "city": "Bratislava", "postal_code": "811 01", "country": "SK"},
            "company": slovak_company()},
        "shipping": {"method_id": pickup, "pickup_point": {"id": "4101", "name": "Z-BOX",
            "street": "Obchodná 1", "city": "Bratislava", "zip": "811 06", "country": "SK"}},
    });
    let staff = sign(&claims("employee"));
    let send = async |uri: &str, body: Value| {
        let call = Call::post(uri, body).key("k").token(&staff);
        call.tenant(c.shop.tenant).send(&c.s).await
    };
    let (status, preview, _) = send("/admin/v1/orders/preview", order.clone()).await;
    assert_eq!(status, StatusCode::OK, "{preview}");
    let checkout = &preview["checkout"];
    assert_eq!(checkout["vat_decision"]["treatment"], "intra_eu_exempt");
    let new = json!({"order": order, "total_minor": 0, "currency": "EUR"});
    let (status, refused, _) = send("/admin/v1/orders", new).await;
    assert_eq!(refused["code"], "checkout_incomplete", "{status} {refused}");
    assert_eq!(*open.lock().unwrap(), [1, 0, 0, 0, 0]);
}

impl Sold<'_> {
    async fn buys_more(&self, changes: Value, difference: i64) -> Value {
        let shown = self.owner_changes(changes).await;
        assert_eq!(shown["due"]["amount_minor"], difference);
        let mut tx = platform::db::tenant_tx(&self.c.runtime, self.c.shop.tenant)
            .await
            .unwrap();
        let attempt: Uuid = sqlx::query_scalar(
            "SELECT id FROM payment_attempts WHERE status = 'pending' AND amount_minor = $1",
        )
        .bind(difference)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        let paid = commerce::payments::Outcome::Succeeded;
        commerce::payments::apply_outcome(&mut tx, attempt, paid, "t")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let url = format!("/admin/v1/orders/{}", self.order);
        let call = Call::get(&url).tenant(self.c.shop.tenant);
        let (_, order, _) = call.token(&sign(&claims("owner"))).send(&self.c.s).await;
        assert_eq!(order["order"]["exception"], Value::Null);
        assert_eq!(order["order"]["total"], shown["new_total"]);
        order["order"].clone()
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_paid_change_in_euros_takes_effect_before_the_rate_of_the_day_is_known(db: PgPool) {
    use commerce::invoicing::Issued;
    let (c, _card) = setup(db.clone()).await.with_card_payouts().await;
    let sold = c.sell(None).await;
    sold.paid_by_card().await;
    let Issued::New(first) = sold.issue().await else {
        panic!("no invoice on payment");
    };
    let issued = sold.document(first).await;
    sqlx::query("DELETE FROM platform.exchange_rates")
        .execute(&db)
        .await
        .unwrap();
    let more = json!({"add": [{"variant_id": c.shop.variants[1], "quantity": 2}]});
    sold.buys_more(more, 1_200).await;
    assert_eq!(sold.issue().await, Issued::RateUnavailable);
    let today = commerce::invoicing::prague::date(chrono::Utc::now());
    let fixing = commerce::invoicing::cnb::Fixing {
        date: today,
        rates: vec![("EUR".into(), 1, 26_000)],
    };
    commerce::invoicing::cnb::store(&c.runtime, &fixing)
        .await
        .unwrap();
    let Issued::New(added) = sold.issue().await else {
        panic!("no invoice once the rate is there");
    };
    let added = sold.document(added).await;
    assert_eq!(added.totals.gross_minor, 1_200);
    assert_eq!(added.taxable_supply_date, today);
    assert_eq!(added.czk_recap.unwrap().rate.rate_milli, 26_000);
    assert_eq!(sold.document(first).await, issued);
    sold.assert_documents_match_the_money().await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_exempt_company_pays_the_difference_without_vat_and_gets_one_invoice(db: PgPool) {
    let (c, _card) = setup(db).await.with_card_payouts().await;
    let sold = c.sell(Some(slovak_company())).await;
    sold.paid_by_card().await;
    let more = json!({"add": [{"variant_id": c.shop.variants[1]}]});
    let order = sold.buys_more(more, 488).await;
    assert_eq!(order["vat_total"]["amount_minor"], 0);
    assert_eq!(sold.issue().await, commerce::invoicing::Issued::NotDue);
    assert_eq!(sold.dispatched_and_invoiced().await, EXEMPT + 488);
    assert_eq!(sold.credit_notes().await, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_coupon_stays_on_the_items_it_was_given_for_when_the_order_gets_dearer(db: PgPool) {
    let (c, _card) = setup(db).await.with_card_payouts().await;
    let cart = c.checkout_cart(3).await;
    let mut tx = platform::db::tenant_tx(&c.runtime, c.shop.tenant)
        .await
        .unwrap();
    let coupon = json!({"code": "TENOFF", "published": true,
                        "discount": {"type": "percent", "basis_points": 1_000}});
    let coupon = serde_json::from_value(coupon).unwrap();
    commerce::promotions::coupons::create(&mut tx, "t", &coupon)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO cart_coupons (tenant_id, cart_id, coupon_id)
         SELECT c.tenant_id, c.id, p.id FROM carts c, coupons p",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let sold = c.sell_cart(cart, None).await;
    sold.paid_by_card().await;
    sold.issue().await;
    let swap = json!({"lines": [{"order_line_id": sold.line, "quantity": 2}],
                      "add": [{"variant_id": c.shop.variants[1], "quantity": 2}]});
    let order = sold.buys_more(swap, 1_200 - 468).await;
    let sums = |n: usize| {
        let line = &order["lines"][n];
        [&line["discount"], &line["total"]].map(|m| m["amount_minor"].as_i64().unwrap())
    };
    assert_eq!([sums(0), sums(1)], [[104, 936], [0, 1_200]]);
    sold.issue().await;
    assert_eq!(sold.credit_notes().await, 1);
    sold.assert_documents_match_the_money().await;
}
