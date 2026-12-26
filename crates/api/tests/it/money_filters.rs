use axum::http::StatusCode;
use chrono::{Duration, Utc};
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::raw_order;

use crate::common::*;
use crate::lists::{Lists, setup};

async fn transfers(c: &Lists) {
    let accounts = "INSERT INTO bank_accounts (id, tenant_id, market_id, currency, iban, account_name)
        VALUES ('0197a8b2-0000-7000-8000-0000000000aa', {t}, {cz}, 'CZK', 'CZ6508000000192000145399', 'Obchod');
        INSERT INTO bank_transactions (id, tenant_id, bank_account_id, bank_tx_id, booked_on,
            amount_minor, currency, variable_symbol, counterparty, counterparty_name, message, source,
            raw, status, reason) VALUES";
    c.sql(
        &c.shop,
        &format!(
            "{accounts}
             ('0197a8b2-0000-7000-8000-000000000001', {{t}}, '0197a8b2-0000-7000-8000-0000000000aa', 'a', '2026-06-30',
              129000, 'CZK', '7001', '123456/0800', 'Jana Nováková', '=HYPERLINK(1)', 'fio_api', '{{}}', 'unmatched', 'unknown_variable_symbol'),
             ('0197a8b2-0000-7000-8000-000000000002', {{t}}, '0197a8b2-0000-7000-8000-0000000000aa', 'b', '2026-07-01',
              50000, 'CZK', NULL, NULL, NULL, NULL, 'gpc', '{{}}', 'dismissed', NULL),
             ('0197a8b2-0000-7000-8000-000000000003', {{t}}, '0197a8b2-0000-7000-8000-0000000000aa', 'c', '2026-07-31',
              129000, 'EUR', '7003', '99/0100', 'Peter Kováč', NULL, 'camt053', '{{}}', 'partial', 'amount_short')"
        ),
    )
    .await;
    c.sql(
        &c.other,
        &format!(
            "{} (platform.uuid_v7(), {{t}}, '0197a8b2-0000-7000-8000-0000000000bb', 'a', '2026-06-30', 129000, 'CZK',
              '7001', NULL, 'Soused', NULL, 'fio_api', '{{}}', 'unmatched', NULL)",
            accounts.replace("0000000000aa", "0000000000bb")
        ),
    )
    .await;
}

const HELD: &str = "'late_payment', status = 'cancelled', payment_status = 'paid'";

async fn held_money(c: &Lists) {
    for (number, exception, placed) in [
        (1, HELD, "2026-06-30T21:59:59Z"),
        (
            2,
            "'duplicate_payment', payment_status = 'paid'",
            "2026-07-31T21:59:59Z",
        ),
    ] {
        let id = raw_order(
            &c.runtime,
            &c.shop,
            c.shop.cz,
            "CZK",
            10_000,
            1,
            "confirmed",
        )
        .await;
        c.sql(
            &c.shop,
            &format!(
                "UPDATE orders SET number = {number}, placed_at = '{placed}', exception = {exception}
                 WHERE id = '{id}'"
            ),
        )
        .await;
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn bank_transactions_are_filtered_by_day_amount_status_and_source(db: PgPool) {
    let c = setup(db).await;
    transfers(&c).await;
    for (query, expected) in [
        ("", vec!["a", "b", "c"]),
        ("status=unmatched", vec!["a"]),
        ("status=unmatched&status=partial", vec!["a", "c"]),
        ("booked_from=2026-07-01", vec!["b", "c"]),
        ("booked_to=2026-06-30", vec!["a"]),
        ("booked_from=2026-07-31&booked_to=2026-07-31", vec!["c"]),
        ("source=connection", vec!["a"]),
        ("source=statement", vec!["b", "c"]),
        ("currency=CZK&amount_min=50001&amount_max=129000", vec!["a"]),
        ("currency=EUR&amount_min=1", vec!["c"]),
        ("q=nov%C3%A1k&source=connection", vec!["a"]),
        ("q=700", vec!["a", "c"]),
    ] {
        let shown = c.shown("bank-transactions", "bank_tx_id", query).await;
        assert_eq!(shown, expected, "{query}");
    }
    assert_eq!(
        c.refused("bank-transactions?amount_min=1").await,
        "currency_required"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn bank_transactions_leave_as_a_file_in_plain_words(db: PgPool) {
    let c = setup(db).await;
    transfers(&c).await;
    assert_eq!(
        c.file(
            "bank-transactions",
            "cs",
            json!({ "booked_to": "2026-07-01" })
        )
        .await,
        [
            "Datum;Plátce;Účet plátce;Variabilní symbol;Zpráva;Částka;Měna;Stav;Důvod;Objednávka;Poznámka;Původ",
            "01.07.2026;;;;;500,00;CZK;Odloženo;;;;Nahraný výpis",
            "30.06.2026;Jana Nováková;'123456/0800;'7001;'=HYPERLINK(1);1290,00;CZK;Nespárováno;Taková objednávka není;;;Přímo z banky",
        ]
    );
    c.exports_personal_data("bank-transactions", "bank_transaction.exported", "nov")
        .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn payment_exceptions_are_filtered_by_kind_and_day(db: PgPool) {
    let c = setup(db).await;
    transfers(&c).await;
    held_money(&c).await;
    for (query, transfers, orders) in [
        ("", vec!["c", "a"], vec!["2", "1"]),
        ("kind=unmatched", vec!["a"], vec![]),
        ("kind=partial&kind=late_payment", vec!["c"], vec!["1"]),
        ("kind=duplicate_payment", vec![], vec!["2"]),
        ("kind=overpaid", vec![], vec![]),
        ("from=2026-07-01", vec!["c"], vec!["2"]),
        ("to=2026-06-30", vec!["a"], vec!["1"]),
    ] {
        let (status, body) = c.get(&format!("payment-exceptions?{query}")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let named = |list: &str, key: &str| -> Vec<String> {
            let rows = body[list].as_array().unwrap().iter();
            rows.map(|r| r[key].as_str().unwrap().to_owned()).collect()
        };
        assert_eq!(
            named("bank_transactions", "bank_tx_id"),
            transfers,
            "{query}"
        );
        assert_eq!(named("orders", "number"), orders, "{query}");
        assert_eq!(body["total"], transfers.len() + orders.len(), "{query}");
    }
    let file = c.file("payment-exceptions", "sk", json!({})).await;
    assert_eq!(file.len(), 5);
    assert_eq!(
        file[0],
        "Problém;Dátum prevodu alebo objednávky;Objednávka;Platiteľ alebo zákazník;Účet platiteľa;Variabilný symbol;Správa;Prišlo;Zostáva vrátiť;Mena"
    );
    assert!(
        file[1].starts_with("Zaplatené dvakrát;31.07.2026;2;"),
        "{}",
        file[1]
    );
    assert!(
        file[2].starts_with("Zaplatené neskoro;30.06.2026;1;"),
        "{}",
        file[2]
    );
    assert!(file[4].starts_with("Prevod bez objednávky;30.06.2026;;Jana Nováková;"));
    let late = json!({ "kind": ["late_payment"] });
    assert_eq!(
        c.file("payment-exceptions", "en", late.clone()).await.len(),
        2
    );
    let body = json!({ "locale": "cs", "filter": late });
    let (status, _) = c
        .export(&claims("clerk"), "payment-exceptions", body.clone())
        .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut stale = claims("boss");
    stale["auth_time"] = json!(now() - 3600);
    let (status, _) = c.export(&stale, "payment-exceptions", body).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    c.sql(
        &c.shop,
        "INSERT INTO bank_transactions (tenant_id, bank_account_id, bank_tx_id, booked_on,
             amount_minor, currency, source, raw, status)
         SELECT {t}, '0197a8b2-0000-7000-8000-0000000000aa', 'n' || n, '2026-09-01', 100, 'CZK',
             'gpc', '{}', 'unmatched' FROM generate_series(1, 100) n",
    )
    .await;
    assert_eq!(
        c.shown("orders", "number", "exception_kind=late_payment")
            .await,
        ["1", "2"],
        "the kind of problem belongs to the queue"
    );
    let linked = "0197a8b2-0000-7000-8000-000000000001";
    for (query, shown) in [
        ("", true),
        ("kind=unmatched", true),
        ("from=2026-06-30&to=2026-09-01", true),
        ("kind=partial", false),
        ("kind=late_payment", false),
        ("from=2026-07-01", false),
        ("to=2026-06-29", false),
    ] {
        let uri = format!("payment-exceptions?transaction={linked}&{query}");
        let (_, body) = c.get(&uri).await;
        let rows = body["bank_transactions"].as_array().unwrap();
        assert_eq!(rows.iter().any(|t| t["id"] == linked), shown, "{query}");
    }
}

async fn returns(c: &Lists) {
    let day = |days: i64| (Utc::now() + Duration::days(days)).to_rfc3339();
    for (number, paid, returned, due, status) in [
        (1, "paid", None, day(-3), "open"),
        (2, "paid", Some(day(-1)), day(-2), "open"),
        (3, "paid", Some(day(-1)), day(9), "open"),
        (4, "unpaid", Some(day(-1)), day(9), "open"),
        (5, "refunded", Some(day(-20)), day(-10), "refunded"),
    ] {
        let id = raw_order(
            &c.runtime,
            &c.shop,
            c.shop.cz,
            "CZK",
            10_000,
            1,
            "delivered",
        )
        .await;
        let returned = returned.map_or("NULL".into(), |at| format!("'{at}'"));
        c.sql(
            &c.shop,
            &format!(
                "UPDATE orders SET number = {number}, payment_status = '{paid}' WHERE id = '{id}';
                 INSERT INTO payment_attempts (tenant_id, order_id, method, status, amount_minor, currency)
                 SELECT {{t}}, id, 'fake', 'succeeded', total_minor, currency FROM orders
                 WHERE id = '{id}' AND payment_status <> 'unpaid';
                 WITH w AS (INSERT INTO withdrawals (tenant_id, order_id, email, locale, channel, status,
                         declaration, refund_due_at, goods_received_at, refunded_at, iban)
                     VALUES ({{t}}, '{id}', 'jana@example.test', 'cs', 'web', '{status}', 'Odstupuji.',
                         '{due}', {returned}, CASE WHEN '{status}' = 'refunded' THEN now() END,
                         'CZ6508000000192000145399')
                     RETURNING id)
                 INSERT INTO return_lines (tenant_id, withdrawal_id, order_line_id, quantity, status)
                 SELECT {{t}}, w.id, l.id, 1, 'requested' FROM w, order_lines l WHERE l.order_id = '{id}'"
            ),
        )
        .await;
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn withdrawals_are_filtered_by_whose_turn_it_is_and_by_deadline(db: PgPool) {
    let c = setup(db).await;
    returns(&c).await;
    let today = Utc::now().date_naive();
    for (query, expected) in [
        (String::new(), vec!["1", "2", "3", "4"]),
        ("open=false".into(), vec!["1", "2", "3", "4", "5"]),
        ("state=awaited".into(), vec!["1"]),
        ("state=to_refund".into(), vec!["2", "3"]),
        ("state=nothing_to_refund".into(), vec!["4"]),
        (
            "open=false&state=refunded&state=awaited".into(),
            vec!["1", "5"],
        ),
        ("overdue=true".into(), vec!["1", "2"]),
        ("open=false&overdue=true&state=to_refund".into(), vec!["2"]),
        (format!("due_from={today}"), vec!["3", "4"]),
        (format!("open=false&due_to={today}"), vec!["1", "2", "5"]),
    ] {
        let shown = c.shown("withdrawals", "order_number", &query).await;
        assert_eq!(shown, expected, "{query}");
    }
    let (_, first) = c.get("withdrawals?open=false&limit=3").await;
    assert_eq!(first["total"], 5);
    let next = first["next_cursor"].as_str().unwrap();
    let (_, rest) = c
        .get(&format!("withdrawals?open=false&limit=3&cursor={next}"))
        .await;
    let numbers = |page: &Value| -> Vec<Value> {
        let rows = page["items"].as_array().unwrap().iter();
        rows.map(|w| w["order_number"].clone()).collect()
    };
    assert_eq!(
        numbers(&first)[..2],
        ["1", "2"],
        "the soonest deadline first"
    );
    assert_eq!(numbers(&rest).last().unwrap(), "5", "settled ones last");
    assert_eq!(rest["next_cursor"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn withdrawals_leave_as_a_file_in_plain_words(db: PgPool) {
    let c = setup(db).await;
    returns(&c).await;
    let file = c
        .file(
            "withdrawals",
            "cs",
            json!({ "state": ["to_refund"], "overdue": true }),
        )
        .await;
    assert_eq!(file.len(), 2);
    assert!(
        file[0].starts_with("Objednávka;Zákazník;E-mail;Vracené zboží;Stav;Oznámeno;"),
        "{}",
        file[0]
    );
    assert!(file[1].starts_with("2;"), "{}", file[1]);
    assert!(file[1].contains(";jana@example.test;1× "), "{}", file[1]);
    assert!(file[1].contains(";Čeká na vrácení peněz;"), "{}", file[1]);
    assert!(
        file[1].contains(";Ano;100,00;CZK;;CZ6508000000192000145399;"),
        "{}",
        file[1]
    );
    let body = json!({ "locale": "cs", "filter": { "state": ["awaited"] } });
    let mut stale = claims("boss");
    stale["auth_time"] = json!(now() - 3600);
    for (who, refused) in [
        (claims("clerk"), StatusCode::FORBIDDEN),
        (stale, StatusCode::UNAUTHORIZED),
    ] {
        let (status, _) = c.export(&who, "withdrawals", body.clone()).await;
        assert_eq!(status, refused);
    }
    assert_eq!(c.logged("withdrawal.exported").await, json!({ "rows": 1 }));
}

#[sqlx::test(migrations = "../../migrations")]
async fn archived_orders_are_filtered_and_leave_as_a_file(db: PgPool) {
    let c = setup(db).await;
    c.sql(
        &c.shop,
        r#"INSERT INTO archived_orders (tenant_id, number, placed_at, email, name, phone, currency,
               total_minor, status_label, address, lines) VALUES
           ({t}, 'A-1', '2023-06-30T21:59:59Z', 'jana@example.test', 'Jana Nováková', '+420777000001', 'CZK', 129000,
            'Vyřízeno', '{"street": "Lipová 7", "city": "Brno", "postal_code": "60200", "country": "CZ"}',
            '[{"sku": "T", "name": "Tričko", "quantity": 2}, {"sku": "M", "name": "Mikina", "quantity": 1}]'),
           ({t}, 'A-2', '2023-06-30T22:00:00Z', 'peter@example.test', NULL, NULL, 'EUR', 4990, 'Vlastní stav 7', NULL, '[]')"#,
    )
    .await;
    c.sql(
        &c.other,
        "INSERT INTO archived_orders (tenant_id, number, placed_at, email, currency, total_minor)
         VALUES ({t}, 'A-1', '2023-06-30T21:59:59Z', 'jana@example.test', 'CZK', 129000)",
    )
    .await;
    for (query, expected) in [
        ("", vec!["A-1", "A-2"]),
        ("q=A-1", vec!["A-1"]),
        ("placed_to=2023-06-30", vec!["A-1"]),
        ("placed_from=2023-07-01", vec!["A-2"]),
        ("currency=EUR", vec!["A-2"]),
        (
            "currency=CZK&total_min=129000&total_max=129000",
            vec!["A-1"],
        ),
        ("currency=CZK&total_min=129001", vec![]),
    ] {
        let shown = c.shown("archived-orders", "number", query).await;
        assert_eq!(shown, expected, "{query}");
    }
    let file = c.file("archived-orders", "sk", json!({})).await;
    assert_eq!(
        file[0],
        "Číslo objednávky;Dátum objednávky;Stav;Stav v predchádzajúcom obchode;Meno;E-mail;Telefón;Firma;Ulica;Mesto;PSČ;Krajina;Tovar;Spolu;Mena"
    );
    let row = |number: &str| file.iter().find(|l| l.starts_with(number)).unwrap();
    assert_eq!(
        row("A-1"),
        "A-1;30.06.2023;Vybavené;Vyřízeno;Jana Nováková;jana@example.test;'+420777000001;;Lipová 7;Brno;'60200;CZ;\"2× Tričko; 1× Mikina\";1290,00;CZK"
    );
    assert!(row("A-2").starts_with("A-2;01.07.2023;Vlastní stav 7;Vlastní stav 7;"));
    c.exports_personal_data("archived-orders", "archived_order.exported", "jana")
        .await;
}
