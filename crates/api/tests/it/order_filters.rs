use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

use crate::common::*;

struct Ctx {
    s: api::AppState,
    shop: Shop,
    other: Shop,
    runtime: PgPool,
    _jwks: Jwks,
}

async fn setup(db: PgPool) -> Ctx {
    let jwks = jwks_server(json!([jwk("a", X_A)])).await;
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "filters").await;
    let other = testkit::storefront::shop(&runtime, "neighbour").await;
    testkit::staff(&runtime, shop.tenant, "boss", "owner").await;
    testkit::staff(&runtime, shop.tenant, "clerk", "staff").await;
    Ctx {
        s: state(runtime.clone(), &jwks, Duration::from_secs(30)),
        shop,
        other,
        runtime,
        _jwks: jwks,
    }
}

impl Ctx {
    async fn order(&self, shop: &Shop, market: Uuid, money: (&str, i64), set: &str) -> Uuid {
        let (currency, total) = money;
        let id = testkit::storefront::raw_order(
            &self.runtime,
            shop,
            market,
            currency,
            total,
            2,
            "confirmed",
        )
        .await;
        self.run(
            shop,
            format!("UPDATE orders SET {set}, updated_at = now() WHERE id = '{id}'"),
        )
        .await;
        id
    }

    async fn run(&self, shop: &Shop, statement: String) {
        let mut tx = platform::db::tenant_tx(&self.runtime, shop.tenant)
            .await
            .unwrap();
        sqlx::query(sqlx::AssertSqlSafe(statement))
            .execute(&mut *tx)
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn list(&self, query: &str) -> (StatusCode, Value) {
        let (status, body, _) = Call::get(&format!("/admin/v1/orders?{query}"))
            .tenant(self.shop.tenant)
            .token(&sign(&claims("clerk")))
            .send(&self.s)
            .await;
        (status, body)
    }

    async fn numbers(&self, query: &str) -> Vec<String> {
        let (status, body) = self.list(query).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        let items = body["items"].as_array().unwrap();
        assert_eq!(
            body["total"],
            items.len(),
            "{query}: the count agrees with the list"
        );
        items
            .iter()
            .map(|o| o["number"].as_str().unwrap().to_owned())
            .collect()
    }

    async fn orders(&self) -> [Uuid; 3] {
        let shop = &self.shop;
        let first = self
            .order(
                shop,
                shop.cz,
                ("CZK", 100_000),
                "number = 1, payment_method = 'bank_transfer', payment_status = 'paid',
                 placed_at = '2026-06-30T21:59:59Z'",
            )
            .await;
        let second = self
            .order(
                shop,
                shop.cz,
                ("CZK", 200_000),
                "number = 2, placed_at = '2026-06-30T22:00:00Z'",
            )
            .await;
        let third = self
            .order(
                shop,
                shop.sk,
                ("EUR", 100_000),
                "number = 3, payment_method = 'bank_transfer', status = 'pending',
                 placed_at = '2026-12-31T23:00:00Z'",
            )
            .await;
        self.order(
            &self.other,
            self.other.cz,
            ("CZK", 100_000),
            "number = 9, payment_method = 'bank_transfer', payment_status = 'paid',
             placed_at = '2026-06-30T21:59:59Z'",
        )
        .await;
        [first, second, third]
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn orders_are_filtered_by_day_market_payment_and_total(db: PgPool) {
    let c = setup(db).await;
    c.orders().await;

    assert_eq!(c.numbers("").await, ["3", "2", "1"]);
    assert_eq!(c.numbers("placed_to=2026-06-30").await, ["1"]);
    assert_eq!(c.numbers("placed_from=2026-07-01").await, ["3", "2"]);
    assert_eq!(
        c.numbers("placed_from=2026-07-01&placed_to=2026-07-01")
            .await,
        ["2"]
    );
    assert_eq!(c.numbers("placed_from=2027-01-01").await, ["3"]);

    let sk = format!("market_id={}", c.shop.sk);
    assert_eq!(c.numbers(&sk).await, ["3"]);
    assert_eq!(c.numbers("payment_status=paid").await, ["1"]);
    assert_eq!(c.numbers("payment_method=bank_transfer").await, ["3", "1"]);
    assert_eq!(c.numbers("payment_method=cod").await, ["2"]);

    assert_eq!(c.numbers("currency=CZK&total_min=100000").await, ["2", "1"]);
    assert_eq!(c.numbers("currency=CZK&total_max=199999").await, ["1"]);
    assert_eq!(
        c.numbers("currency=EUR&total_min=100000&total_max=100000")
            .await,
        ["3"]
    );

    assert_eq!(
        c.numbers(
            "payment_method=bank_transfer&placed_to=2026-12-31&status=confirmed&currency=CZK"
        )
        .await,
        ["1"],
        "filters combine"
    );
    let (_, page) = c.list("payment_method=bank_transfer&limit=1").await;
    assert_eq!(
        (&page["total"], page["items"].as_array().unwrap().len()),
        (&json!(2), 1)
    );

    let (status, body) = c.list("total_min=100").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "currency_required");
    for unknown in [
        "payment_status=maybe",
        "payment_method=barter",
        "status=confirmed&status=lost",
        "market_id=cz",
        "currency=USD",
        "placed_from=yesterday",
    ] {
        assert_eq!(
            c.list(unknown).await.0,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{unknown}"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_filter_takes_several_values_and_the_export_holds_what_the_list_counts(db: PgPool) {
    let c = setup(db).await;
    c.orders().await;
    c.order(
        &c.shop,
        c.shop.cz,
        ("CZK", 300_000),
        "number = 4, payment_method = 'stripe', payment_status = 'refunded', status = 'shipped',
         placed_at = '2027-01-02T10:00:00Z'",
    )
    .await;
    let (cz, sk) = (c.shop.cz, c.shop.sk);
    for (query, filter, expected) in [
        (
            "status=confirmed&status=pending".to_owned(),
            json!({"status": ["confirmed", "pending"]}),
            &["3", "2", "1"][..],
        ),
        (
            "payment_status=paid&payment_status=refunded".to_owned(),
            json!({"payment_status": ["paid", "refunded"]}),
            &["4", "1"],
        ),
        (
            "payment_method=stripe&payment_method=cod".to_owned(),
            json!({"payment_method": ["stripe", "cod"]}),
            &["4", "2"],
        ),
        (
            format!("market_id={cz}&market_id={sk}"),
            json!({"market_id": [cz, sk]}),
            &["4", "3", "2", "1"],
        ),
        (
            format!("market_id={sk}&market_id={}", c.other.cz),
            json!({"market_id": [sk, c.other.cz]}),
            &["3"],
        ),
        (
            format!(
                "status=confirmed&status=shipped&payment_method=stripe&payment_method=bank_transfer&market_id={cz}"
            ),
            json!({"status": ["confirmed", "shipped"], "market_id": [cz],
                   "payment_method": ["stripe", "bank_transfer"]}),
            &["4", "1"],
        ),
        (
            "status=shipped&status=pending&payment_status=paid".to_owned(),
            json!({"status": ["shipped", "pending"], "payment_status": ["paid"]}),
            &[],
        ),
        (
            "status=confirmed&status=confirmed".to_owned(),
            json!({"status": ["confirmed", "confirmed"]}),
            &["2", "1"],
        ),
    ] {
        assert_eq!(c.numbers(&query).await, expected, "{query}");
        let exported = c.exported(json!({"filter": filter})).await;
        assert_eq!(exported, expected, "{filter}");
    }

    let markets = vec![sk.to_string(); 51];
    let at_most = markets[..50].join("&market_id=");
    assert_eq!(c.numbers(&format!("market_id={at_most}")).await, ["3"]);
    let (status, body) = c
        .list(&format!("market_id={}", markets.join("&market_id=")))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["code"], "too_many_values");
    for filter in [
        json!({"market_id": markets}),
        json!({"status": ["confirmed", "lost"]}),
    ] {
        let (status, body) = c.export(&claims("boss"), json!({"filter": filter})).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    }
}

impl Ctx {
    async fn export(&self, user: &Value, orders: Value) -> (StatusCode, String) {
        let (status, text, _) = self.export_in("en", user, orders).await;
        (status, text)
    }

    async fn export_in(
        &self,
        locale: &str,
        user: &Value,
        orders: Value,
    ) -> (StatusCode, String, String) {
        let body = json!({"locale": locale, "orders": orders});
        let (status, text, res) = Call::post("/admin/v1/orders/export", body)
            .tenant(self.shop.tenant)
            .token(&sign(user))
            .send_text(&self.s)
            .await;
        if status == StatusCode::OK {
            assert_eq!(res.headers()["content-type"], "text/csv; charset=utf-8");
            assert_eq!(res.headers()["cache-control"], "no-store");
        }
        let file = res.headers().get("content-disposition");
        let file = file.map_or("", |v| v.to_str().unwrap()).to_owned();
        (status, text, file)
    }

    async fn exported(&self, selection: Value) -> Vec<String> {
        let (status, csv) = self.export(&claims("boss"), selection).await;
        assert_eq!(status, StatusCode::OK, "{csv}");
        csv.lines()
            .skip(1)
            .map(|line| line.split(';').next().unwrap().to_owned())
            .collect()
    }

    async fn many(&self, count: i64) {
        self.run(
            &self.shop,
            format!(
                "WITH c AS (INSERT INTO carts (tenant_id, market_id, locale, currency, status)
                     SELECT '{tenant}', '{market}', 'cs', 'CZK', 'converted'
                     FROM generate_series(1, {count}) RETURNING id)
                 INSERT INTO orders (tenant_id, number, market_id, cart_id, email, locale, currency,
                     status, payment_status, fulfillment_status, ship_to_country, vat_payer,
                     subtotal_minor, discount_minor, shipping_minor, payment_fee_minor, tax_minor,
                     rounding_minor, total_minor, vat_recap, shipping_method_snapshot,
                     payment_method)
                 SELECT '{tenant}', 1000 + row_number() OVER (), '{market}', id, 'many@example.test',
                     'cs', 'CZK', 'confirmed', 'paid', 'unfulfilled', 'CZ', true, 100, 0, 0, 0, 0,
                     0, 100, '[]', jsonb_build_object('carrier', 'ppl'), 'cod'
                 FROM c",
                tenant = self.shop.tenant,
                market = self.shop.cz,
            ),
        )
        .await;
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_export_holds_every_matching_order_in_the_order_of_the_list(db: PgPool) {
    let c = setup(db).await;
    let [first, second, _] = c.orders().await;
    let foreign = c
        .order(&c.other, c.other.cz, ("CZK", 100), "number = 8")
        .await;

    assert_eq!(c.exported(json!({"filter": {}})).await, ["3", "2", "1"]);
    let filter = json!({"payment_method": ["bank_transfer"], "placed_to": "2026-06-30"});
    assert_eq!(c.exported(json!({"filter": filter})).await, ["1"]);
    assert_eq!(
        c.exported(json!({"ids": [first, foreign, second]})).await,
        ["2", "1"],
        "never another shop's order"
    );
    let (status, body) = c
        .export(&claims("boss"), json!({"filter": {"total_min": 1}}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");

    c.many(1100).await;
    let all = c.exported(json!({"filter": {"q": "many@"}})).await;
    assert_eq!(all.len(), 1100, "every match, not a page or a batch");
    let (_, page) = c.list("q=many@&limit=100").await;
    let listed: Vec<&str> = page["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["number"].as_str().unwrap())
        .collect();
    assert_eq!(all[..100], listed);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_day_in_the_reports_holds_the_orders_the_list_shows_for_it(db: PgPool) {
    let c = setup(db).await;
    for (number, placed_at) in [
        (1, "2026-03-28T23:30:00+01:00"),
        (2, "2026-03-29T00:30:00+01:00"),
        (3, "2026-03-29T23:30:00+02:00"),
        (4, "2026-03-30T00:30:00+02:00"),
        (5, "2026-10-24T23:30:00+02:00"),
        (6, "2026-10-25T00:30:00+02:00"),
        (7, "2026-10-25T23:30:00+01:00"),
        (8, "2026-10-26T00:30:00+01:00"),
    ] {
        let set = format!("number = {number}, placed_at = '{placed_at}'");
        c.order(&c.shop, c.shop.cz, ("CZK", 100), &set).await;
    }
    let report = async |from: &str, to: &str| -> Value {
        let uri = format!("/admin/v1/analytics/dashboard?from={from}&to={to}");
        let call = Call::get(&uri).tenant(c.shop.tenant);
        let (status, body, _) = call.token(&sign(&claims("clerk"))).send(&c.s).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body
    };

    for (from, to, expected) in [
        ("2026-03-28", "2026-03-28", vec!["1"]),
        ("2026-03-29", "2026-03-29", vec!["3", "2"]),
        ("2026-03-30", "2026-03-30", vec!["4"]),
        ("2026-10-24", "2026-10-24", vec!["5"]),
        ("2026-10-25", "2026-10-25", vec!["7", "6"]),
        ("2026-10-26", "2026-10-26", vec!["8"]),
        ("2026-02-28", "2026-03-29", vec!["3", "2", "1"]),
    ] {
        let listed = c
            .numbers(&format!("placed_from={from}&placed_to={to}"))
            .await;
        assert_eq!(listed, expected, "{from} to {to}");
        let filter = json!({"placed_from": from, "placed_to": to});
        assert_eq!(c.exported(json!({"filter": filter})).await, expected);
        let counted = report(from, to).await;
        assert_eq!(
            counted["sales"][0]["orders"],
            expected.len(),
            "{from} to {to}"
        );
        let sold = &counted["top_products"][0]["units"];
        assert_eq!(*sold, 2 * expected.len(), "{from} to {to}");
    }

    let year = report("2026-01-01", "2026-12-31").await;
    let days: Vec<_> = year["daily_sales"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["date"].as_str().unwrap(), d["orders"].as_i64().unwrap()))
        .collect();
    let spring = [("2026-03-28", 1), ("2026-03-29", 2), ("2026-03-30", 1)];
    let autumn = [("2026-10-24", 1), ("2026-10-25", 2), ("2026-10-26", 1)];
    assert_eq!(days, [spring, autumn].concat());
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_exported_order_opens_in_czech_excel(db: PgPool) {
    let c = setup(db).await;
    let id = c
        .order(
            &c.shop,
            c.shop.cz,
            ("CZK", 123_450),
            "number = 7, placed_at = '2026-06-30T22:05:00Z', email = 'jana@example.test',
             phone = '+420777123456', rounding_minor = -50, tax_minor = 21400,
             payment_method = 'bank_transfer', payment_status = 'paid',
             shipping_method_snapshot = '{\"name\": \"PPL\"}',
             company = '{\"country\": \"CZ\", \"name\": \"Firma; s.r.o.\",
                         \"registration_number\": \"01234567\", \"vat_number\": \"CZ01234567\"}'",
        )
        .await;
    c.run(
        &c.shop,
        format!(
            "INSERT INTO order_addresses (tenant_id, order_id, kind, name, street, city, postal_code,
                                          country)
             SELECT tenant_id, id, k.kind, k.name, 'Dlouhá 12', 'Praha', '110 00', 'CZ'
             FROM orders, (VALUES ('shipping', 'Petr Malý'), ('billing', '=1+1')) k(kind, name)
             WHERE id = '{id}'"
        ),
    )
    .await;
    let market: String = {
        let (_, body, _) = Call::get("/admin/v1/markets")
            .tenant(c.shop.tenant)
            .token(&sign(&claims("clerk")))
            .send(&c.s)
            .await;
        let markets = body["items"]
            .as_array()
            .or(body.as_array())
            .unwrap()
            .clone();
        let cz = markets.iter().find(|m| m["id"] == c.shop.cz.to_string());
        cz.unwrap()["name"].as_str().unwrap().to_owned()
    };
    let columns = [
        (
            "cs",
            "objednavky",
            "Číslo objednávky;Datum objednávky;Stav objednávky;Stav platby;Způsob platby;\
             Stav doručení;Trh;E-mail;Telefon;Jméno;Firma;IČO;DIČ (SK);DIČ (CZ) / IČ DPH;Ulice;Město;\
             PSČ;Země;Doručení: jméno;Doručení: ulice;Doručení: město;Doručení: PSČ;\
             Doručení: země;Způsob dopravy;Kusů;Měna;Mezisoučet;Sleva;Doprava;\
             Poplatek za platbu;Zaokrouhlení;DPH celkem;Celkem",
            "Potvrzená;Zaplaceno;Bankovní převod;Neodesláno",
        ),
        (
            "sk",
            "objednavky",
            "Číslo objednávky;Dátum objednávky;Stav objednávky;Stav platby;Spôsob platby;\
             Stav doručenia;Trh;E-mail;Telefón;Meno;Firma;IČO;DIČ (SK);DIČ (CZ) / IČ DPH;Ulica;\
             Mesto;PSČ;Krajina;Doručenie: meno;Doručenie: ulica;Doručenie: mesto;Doručenie: PSČ;\
             Doručenie: krajina;Spôsob dopravy;Kusov;Mena;Medzisúčet;Zľava;Doprava;\
             Poplatok za platbu;Zaokrúhlenie;DPH spolu;Spolu",
            "Potvrdená;Zaplatené;Bankový prevod;Neodoslané",
        ),
        (
            "en",
            "orders",
            "Order number;Order date;Order status;Payment status;Payment method;Delivery status;\
             Market;Email;Phone;Name;Company;Company ID (IČO);Tax ID (DIČ);VAT ID;Street;City;\
             Postal code;Country;Delivery: name;Delivery: street;Delivery: city;\
             Delivery: postal code;Delivery: country;Shipping method;Items;Currency;Subtotal;\
             Discount;Shipping;Payment fee;Rounding;VAT total;Total",
            "Confirmed;Paid;Bank transfer;Not shipped",
        ),
    ];
    for (locale, file, headers, states) in columns {
        let (status, csv, disposition) = c
            .export_in(locale, &claims("boss"), json!({"filter": {"q": "7"}}))
            .await;
        assert_eq!(status, StatusCode::OK, "{csv}");
        assert_eq!(
            csv,
            format!(
                "\u{feff}{headers}\r\n\
                 7;01.07.2026 00:05;{states};{market};jana@example.test;'+420777123456;'=1+1;\
                 \"Firma; s.r.o.\";'01234567;;CZ01234567;Dlouhá 12;Praha;'110 00;CZ;Petr Malý;\
                 Dlouhá 12;Praha;'110 00;CZ;PPL;2;CZK;1234,50;0,00;0,00;0,00;-0,50;214,00;\
                 1234,50\r\n"
            )
        );
        let day = disposition
            .strip_prefix(&format!("attachment; filename=\"{file}-"))
            .and_then(|rest| rest.strip_suffix(".csv\""))
            .unwrap_or_else(|| panic!("{disposition}"));
        assert!(day.parse::<chrono::NaiveDate>().is_ok(), "{disposition}");
    }
    let (status, body, _) = c
        .export_in("de", &claims("boss"), json!({"filter": {}}))
        .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_export_needs_an_admin_who_signed_in_just_now_and_is_audited(db: PgPool) {
    let c = setup(db).await;
    c.orders().await;
    let filter = json!({"filter": {"q": "buyer@example.com"}});
    let (status, _) = c.export(&claims("clerk"), filter.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut stale = claims("boss");
    stale["auth_time"] = json!(now() - 3600);
    let (status, body) = c.export(&stale, filter.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert!(body.contains("reauth_required"), "{body}");

    assert_eq!(c.exported(filter).await.len(), 3);
    let (status, log, _) = Call::get("/admin/v1/audit-log?area=orders")
        .tenant(c.shop.tenant)
        .token(&sign(&claims("boss")))
        .send(&c.s)
        .await;
    assert_eq!(status, StatusCode::OK, "{log}");
    let entries = log["items"].as_array().unwrap();
    assert_eq!(entries.len(), 1, "a refused export leaves no entry: {log}");
    let entry = &entries[0];
    assert_eq!(
        (&entry["actor"], &entry["action"], &entry["entity"]),
        (&json!("boss"), &json!("order.exported"), &json!("order"))
    );
    assert_eq!(
        entry["diff"],
        json!({"rows": 3}),
        "a count and no filter value"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_export_is_refused_rather_than_cut(db: PgPool) {
    let c = setup(db).await;
    c.many(50_001).await;
    let (status, body) = c.export(&claims("boss"), json!({"filter": {}})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert!(body.contains("too_many_orders"), "{body}");
    c.run(
        &c.shop,
        "UPDATE orders SET status = 'pending' WHERE number = 1001".to_owned(),
    )
    .await;
    let rows = c
        .exported(json!({"filter": {"status": ["confirmed"]}}))
        .await
        .len();
    assert_eq!(rows, 50_000);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_row_of_the_list_shows_the_goods_the_carrier_and_what_the_order_waits_for(db: PgPool) {
    let c = setup(db).await;
    let shipped_by = |carrier: &str, number: i32| {
        format!(
            "number = {number}, payment_method = 'fake', payment_status = 'paid',
             shipping_method_snapshot = jsonb_build_object('carrier', '{carrier}')"
        )
    };
    let shop = &c.shop;
    let money = ("CZK", 100_000);
    let big = c.order(shop, shop.cz, money, &shipped_by("ppl", 1)).await;
    let small = c
        .order(shop, shop.cz, money, &shipped_by("personal_pickup", 2))
        .await;
    c.run(
        shop,
        format!(
            "WITH a AS (INSERT INTO assets (tenant_id, status, key, variants)
                 VALUES ('{}', 'ready', 'tee', '[{{\"width\": 320, \"height\": 320,
                     \"format\": \"webp\", \"key\": \"media/tee-320.webp\", \"bytes\": 1}}]')
                 RETURNING id, tenant_id)
             INSERT INTO product_media (tenant_id, product_id, asset_id, position)
             SELECT tenant_id, '{}', id, 0 FROM a",
            shop.tenant, shop.product
        ),
    )
    .await;
    c.run(
        shop,
        format!(
            "INSERT INTO order_lines (tenant_id, order_id, position, variant_id, product_id, sku,
                 name, quantity, unit_gross_minor, base_minor, discount_minor, total_minor,
                 tax_rate, tax_minor, net_minor)
             SELECT tenant_id, order_id, position + n, NULL,
                 CASE WHEN n <> 1 THEN product_id END, sku, name, 1, unit_gross_minor, base_minor,
                 discount_minor, total_minor, tax_rate, tax_minor, net_minor
             FROM order_lines, generate_series(1, 4) n WHERE order_id = '{big}'"
        ),
    )
    .await;

    let row = async |id: Uuid| {
        let (status, body) = c.list("").await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let items = body["items"].as_array().unwrap().clone();
        let id = id.to_string();
        items.into_iter().find(|o| o["id"] == id).unwrap()
    };
    let picture = "media/tee-320.webp";
    let first = row(big).await;
    assert_eq!(first["pictures"], json!([picture, null, picture]));
    assert_eq!(first["line_count"], 5);
    assert_eq!(first["carrier"], "ppl");
    assert_eq!(first["change_waits"], false);
    assert_eq!(first["refund_on_its_way"], false);
    let second = row(small).await;
    assert_eq!(second["pictures"], json!([picture]));
    assert_eq!(second["line_count"], 1);
    assert_eq!(second["carrier"], "personal_pickup");

    c.run(
        shop,
        format!(
            "WITH a AS (INSERT INTO payment_attempts (tenant_id, order_id, method, status,
                            amount_minor, currency)
                        VALUES ('{}', '{big}', 'fake', 'succeeded', 100000, 'CZK')
                        RETURNING id, tenant_id, order_id)
             INSERT INTO refunds (tenant_id, order_id, attempt_id, amount_minor, currency, status,
                                  created_by)
             SELECT tenant_id, order_id, id, 100, 'CZK', 'pending', 't' FROM a",
            shop.tenant
        ),
    )
    .await;
    assert_eq!(row(big).await["refund_on_its_way"], true);
    assert_eq!(row(small).await["refund_on_its_way"], false);
}
