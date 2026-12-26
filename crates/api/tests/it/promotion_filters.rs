use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::common::*;
use crate::lists::{Lists, setup};

async fn discounts(c: &Lists) {
    let codes = "INSERT INTO coupons (tenant_id, code, kind, value, currency, min_subtotal_minor,
             starts_at, ends_at, usage_limit, used_count, published) VALUES
         ({t}, 'JARO10', 'percent', 1250, 'CZK', 50000, now() + interval '1 day', NULL, NULL, 0, true),
         ({t}, 'LETO20', 'fixed', 10000, 'CZK', NULL, now() - interval '9 days', NULL, 5, 4, false),
         ({t}, 'ZIMA', 'free_shipping', NULL, NULL, NULL, NULL, now() - interval '1 day', 5, 5, false),
         ({t}, 'VIP', 'percent', 1000, NULL, NULL, NULL, NULL, 5, 5, false);";
    let sales = "INSERT INTO sales (tenant_id, name, kind, value, currency, starts_at, ends_at, targets)
         VALUES
         ({t}, 'Jarní výprodej', 'percent', 1500, NULL, now() + interval '1 day', NULL, '{\"all\": true}'),
         ({t}, '=Letní', 'fixed', 5000, 'CZK', now() - interval '1 day', NULL, '{\"product_ids\": [\"PRODUCT\"]}'),
         ({t}, 'Zimní výprodej', 'percent', 1000, NULL, now() - interval '9 days', now() - interval '1 day',
          '{\"product_ids\": [\"0197a8b2-0000-7000-8000-000000000001\"]}')";
    let sales = sales.replace("PRODUCT", &c.shop.product.to_string());
    c.sql(&c.shop, &format!("{codes}{sales}")).await;
    c.sql(&c.other, codes).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn coupons_and_sales_are_filtered_by_name_kind_and_what_they_do_now(db: PgPool) {
    let c = setup(db).await;
    discounts(&c).await;
    for (query, expected) in [
        ("", vec!["JARO10", "LETO20", "VIP", "ZIMA"]),
        ("q=leto", vec!["LETO20"]),
        ("kind=percent", vec!["JARO10", "VIP"]),
        ("kind=fixed&kind=free_shipping", vec!["LETO20", "ZIMA"]),
        ("state=scheduled", vec!["JARO10"]),
        ("state=running", vec!["LETO20"]),
        ("state=ended", vec!["ZIMA"]),
        ("state=used_up&state=scheduled", vec!["JARO10", "VIP"]),
        ("state=used_up&kind=fixed", vec![]),
    ] {
        assert_eq!(c.shown("coupons", "code", query).await, expected, "{query}");
    }
    for (query, expected) in [
        ("", vec!["=Letní", "Jarní výprodej", "Zimní výprodej"]),
        ("q=V%C3%9DPRODEJ", vec!["Jarní výprodej", "Zimní výprodej"]),
        ("kind=fixed", vec!["=Letní"]),
        ("state=running", vec!["=Letní"]),
        (
            "state=scheduled&state=ended",
            vec!["Jarní výprodej", "Zimní výprodej"],
        ),
        ("state=used_up", vec![]),
    ] {
        assert_eq!(c.shown("sales", "name", query).await, expected, "{query}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn coupons_and_sales_leave_as_a_file_in_plain_words(db: PgPool) {
    let c = setup(db).await;
    discounts(&c).await;
    let codes = c
        .file("coupons", "cs", json!({ "state": ["scheduled"] }))
        .await;
    assert_eq!(
        codes[0],
        "Kód;Stav;Druh slevy;Sleva v %;Sleva částkou;Nákup nejméně za;Měna;Platí od;Platí do;Použito;Nejvýše použití;Nejvýše použití na zákazníka;Pro všechny zákazníky"
    );
    assert_eq!(codes.len(), 2);
    assert!(
        codes[1].starts_with("JARO10;Naplánováno;Procentní;12,5;;500,00;CZK;"),
        "{}",
        codes[1]
    );
    assert!(codes[1].ends_with(";;0;;;Ano"), "{}", codes[1]);
    let sales = c.file("sales", "cs", json!({})).await;
    assert_eq!(
        sales[0],
        "Název;Stav;Platí pro;Druh slevy;Sleva v %;Sleva částkou;Měna;Platí od;Platí do"
    );
    let row = |name: &str| sales.iter().find(|l| l.contains(name)).unwrap();
    assert!(row("Jarní").contains(";Naplánováno;Všechny produkty;Procentní;15;;;"));
    assert!(row("'=Letní").contains(";Pevná částka;;50,00;CZK;"));
    assert!(
        !row("'=Letní").contains(";Smazané"),
        "the product has a name"
    );
    assert!(row("Zimní").contains(";Skončilo;Smazané produkty nebo kategorie;"));
    let body = json!({ "locale": "cs", "filter": {} });
    for list in ["coupons", "sales"] {
        let (status, _) = c.export(&claims("clerk"), list, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    assert_eq!(c.logged("coupon.exported").await, json!({ "rows": 1 }));
    assert_eq!(c.logged("sale.exported").await, json!({ "rows": 3 }));
}

#[sqlx::test(migrations = "../../migrations")]
async fn reviews_are_filtered_by_stars_reply_and_day(db: PgPool) {
    let c = setup(db).await;
    let product = c.shop.product;
    c.sql(
        &c.shop,
        &format!(
            "INSERT INTO reviews (tenant_id, product_id, customer_name, rating, title, body, status, verified,
                 locale, reply, replied_at, created_at, published_at) VALUES
             ({{t}}, '{product}', 'Jana', 5, 'Skvělé', 'Sedí.', 'published', true, 'cs', 'Děkujeme!',
              '2026-07-02T10:00:00Z', '2026-06-30T21:59:59Z', now()),
             ({{t}}, '{product}', 'Petr', 1, 'Malé', '=1+1', 'published', false, 'cs', NULL, NULL,
              '2026-06-30T22:00:00Z', now()),
             ({{t}}, '{product}', 'Eva', 4, 'Dobré', 'Jana doporučila.', 'pending', false, 'cs', NULL, NULL,
              '2026-08-01T10:00:00Z', NULL)"
        ),
    )
    .await;
    for (query, expected) in [
        ("", vec!["Eva", "Jana", "Petr"]),
        ("q=JANA", vec!["Eva", "Jana"]),
        ("status=published", vec!["Jana", "Petr"]),
        ("rating=1", vec!["Petr"]),
        ("rating=4&rating=5", vec!["Eva", "Jana"]),
        ("replied=true", vec!["Jana"]),
        ("replied=false&status=published", vec!["Petr"]),
        ("written_to=2026-06-30", vec!["Jana"]),
        (
            "written_from=2026-07-01&written_to=2026-07-31",
            vec!["Petr"],
        ),
    ] {
        assert_eq!(
            c.shown("reviews", "customer_name", query).await,
            expected,
            "{query}"
        );
    }
    let file = c.file("reviews", "cs", json!({ "rating": [5, 1] })).await;
    assert_eq!(
        file[0],
        "Datum;Produkt;Zákazník;Počet hvězdiček;Nadpis;Text;Stav;Ověřený nákup;Odpověď obchodu;Datum odpovědi"
    );
    let row = |name: &str| file.iter().find(|l| l.contains(name)).unwrap();
    assert_eq!(file.len(), 3);
    assert!(row(";Jana;").starts_with("30.06.2026;"));
    assert!(row(";Jana;").ends_with(";5;Skvělé;Sedí.;Zveřejněná;Ano;Děkujeme!;02.07.2026"));
    assert!(row(";Petr;").ends_with(";1;Malé;'=1+1;Zveřejněná;Ne;;"));
    c.exports_personal_data("reviews", "review.exported", "petr")
        .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn emails_are_filtered_by_kind_and_day(db: PgPool) {
    let c = setup(db).await;
    c.sql(
        &c.shop,
        "INSERT INTO email_messages (tenant_id, stream, template, idempotency_key, to_email, locale, subject,
             status, created_at, accepted_at) VALUES
         ({t}, 'transactional', 'order_shipped', 'a', 'jana@example.test', 'cs', 'Na cestě', 'accepted',
          '2026-06-30T21:59:59Z', '2026-06-30T22:00:00Z'),
         ({t}, 'marketing', 'campaign', 'b', 'petr@example.test', 'cs', '=Sleva', 'failed',
          '2026-06-30T22:00:00Z', NULL),
         ({t}, 'transactional', 'invented', 'c', 'erased@erased.invalid', 'cs', 'Pro Evu', 'accepted',
          '2026-08-01T10:00:00Z', '2026-08-01T10:00:00Z')",
    )
    .await;
    let boss = sign(&claims("boss"));
    let shown = async |query: &str| -> Vec<String> {
        let uri = format!("/admin/v1/emails?{query}");
        let call = Call::get(&uri).tenant(c.shop.tenant).token(&boss);
        let (status, body, _) = call.send(&c.s).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        let items = body["items"].as_array().unwrap();
        assert_eq!(body["total"], items.len(), "{query}");
        let mut subjects: Vec<_> = items
            .iter()
            .map(|m| m["subject"].as_str().unwrap().to_owned())
            .collect();
        subjects.sort();
        subjects
    };
    for (query, expected) in [
        ("", vec!["=Sleva", "Na cestě", "Pro Evu"]),
        (
            "template=campaign&template=order_shipped",
            vec!["=Sleva", "Na cestě"],
        ),
        ("status=failed", vec!["=Sleva"]),
        (
            "status=failed&status=accepted&stream=transactional",
            vec!["Na cestě", "Pro Evu"],
        ),
        ("to=JANA", vec!["Na cestě"]),
        ("created_to=2026-06-30", vec!["Na cestě"]),
        (
            "created_from=2026-07-01&created_to=2026-07-31",
            vec!["=Sleva"],
        ),
    ] {
        assert_eq!(shown(query).await, expected, "{query}");
    }
    let file = c.file("emails", "cs", json!({})).await;
    assert_eq!(
        file[0],
        "Vytvořeno;Komu;Druh e-mailu;Předmět;Stav;Odesláno;Odesílání vzdáno"
    );
    let row = |part: &str| file.iter().find(|l| l.contains(part)).unwrap();
    assert_eq!(
        row("jana@"),
        "30.06.2026 23:59;jana@example.test;Odeslání objednávky;Na cestě;Odesláno;01.07.2026 00:00;"
    );
    assert!(row("petr@").contains(";'=Sleva;Neodesláno;;"));
    assert!(
        row("01.08.2026").contains(";;Jiný e-mail;;Odesláno;"),
        "an erased person stays erased"
    );
    let one = json!({ "locale": "cs", "filter": { "to": "jana" } });
    let (status, _) = c.export(&claims("clerk"), "emails", one.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut stale = claims("boss");
    stale["auth_time"] = json!(now() - 3600);
    let (status, _) = c.export(&stale, "emails", one.clone()).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    c.export(&claims("boss"), "emails", one).await;
    assert_eq!(c.logged("email.exported").await, json!({ "rows": 1 }));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_activity_log_leaves_as_sentences(db: PgPool) {
    let c = setup(db).await;
    c.sql(
        &c.shop,
        r#"INSERT INTO audit_log (id, tenant_id, actor, action, entity, entity_id, diff, at) VALUES
           ('0197a8b2-0000-7000-8000-000000000001', {t}, 'boss', 'coupon.created', 'coupon', NULL, '{"after": {"code": "=JARO10"}}', '2026-06-30T21:59:59Z'),
           ('0197a8b2-0000-7000-8000-000000000002', {t}, 'system', 'page.created', 'page', NULL, '{"after": {"kind": "blog_post", "name": "Novinky"}}', '2026-07-01T10:00:00Z'),
           ('0197a8b2-0000-7000-8000-000000000003', {t}, 'gone', 'coupon.deleted', 'coupon', NULL, '{"before": {"code": "LETO"}}', '2026-07-02T10:00:00Z'),
           ('0197a8b2-0000-7000-8000-000000000004', {t}, 'boss', 'shipping_method.created', 'shipping_method', platform.uuid_v7()::text, '{"name_i18n": {"cs": "Kurýr", "sk": "Kuriér"}}', '2026-07-03T10:00:00Z'),
           ('0197a8b2-0000-7000-8000-000000000005', {t}, 'boss', 'domain.added', 'domain', 'obchod.example', '{}', '2026-07-04T10:00:00Z')"#,
    )
    .await;
    let boss = sign(&claims("boss"));
    let shown = async |query: &str| -> (Value, usize) {
        let uri = format!("/admin/v1/audit-log?to=2026-08-01T00:00:00Z&{query}");
        let call = Call::get(&uri).tenant(c.shop.tenant).token(&boss);
        let (status, body, _) = call.send(&c.s).await;
        assert_eq!(status, StatusCode::OK, "{query}: {body}");
        let shown = body["items"].as_array().unwrap().len();
        (body["total"].clone(), shown)
    };
    for (query, expected) in [
        ("area=discounts", 2),
        ("area=discounts&area=store", 3),
        ("area=discounts&actor=gone&actor=boss", 2),
        ("actor=gone", 1),
        ("q=novinky", 1),
        ("area=discounts&from=2026-07-02T00:00:00Z", 1),
    ] {
        assert_eq!(shown(query).await, (json!(expected), expected), "{query}");
    }
    let old = json!({ "area": ["discounts", "store"], "to": "2026-08-01T00:00:00Z" });
    assert_eq!(
        c.file("audit-log", "cs", old).await,
        [
            "Kdy;Kdo;Oblast;Co se stalo;Čeho se to týká",
            "02.07.2026 12:00;Bývalý člen týmu;Slevy;Smazán kupón;LETO",
            "01.07.2026 12:00;Automaticky;Internetový obchod;Vytvořen článek;Novinky",
            "30.06.2026 23:59;boss@example.test;Slevy;Vytvořen kupón;'=JARO10",
        ]
    );
    let set = json!({ "area": ["settings"], "from": "2026-07-01T00:00:00Z", "to": "2026-08-01T00:00:00Z" });
    let file = c.file("audit-log", "sk", set).await;
    assert!(file[1].ends_with(";obchod.example"), "{}", file[1]);
    assert!(file[2].ends_with(";Kuriér"), "{}", file[2]);
    let body = json!({ "locale": "cs", "filter": { "actor": ["gone"] } });
    let mut stale = claims("boss");
    stale["auth_time"] = json!(now() - 3600);
    for (who, refused) in [
        (claims("clerk"), StatusCode::FORBIDDEN),
        (stale, StatusCode::UNAUTHORIZED),
    ] {
        assert_eq!(c.export(&who, "audit-log", body.clone()).await.0, refused);
    }
    c.export(&claims("boss"), "audit-log", body).await;
    assert_eq!(c.logged("activity.exported").await, json!({ "rows": 1 }));
}
