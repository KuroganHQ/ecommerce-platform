use serde_json::json;
use sqlx::PgPool;

use crate::lists::{Lists, setup};

async fn people(c: &Lists) {
    let order = "INSERT INTO carts (id, tenant_id, market_id, locale, currency, status)
         SELECT id, {t}, {cz}, 'cs', currency, 'converted' FROM bought;
         INSERT INTO orders (id, tenant_id, number, market_id, cart_id, customer_id, email, locale,
             currency, status, payment_status, fulfillment_status, ship_to_country, vat_payer,
             subtotal_minor, discount_minor, shipping_minor, payment_fee_minor, tax_minor,
             rounding_minor, total_minor, vat_recap, shipping_method_snapshot, payment_method,
             placed_at)
         SELECT b.id, {t}, b.number, {cz}, b.id, c.id, c.email, 'cs', b.currency, 'delivered',
             'paid', 'delivered', 'CZ', true, b.total, 0, 0, 0, 0, 0, b.total, '[]', '{}', 'fake',
             b.placed_at::timestamptz
         FROM bought b JOIN customers c ON c.email = b.email;
         INSERT INTO payment_attempts (id, tenant_id, order_id, method, status, amount_minor, currency)
         SELECT id, {t}, id, 'fake', 'succeeded', total, currency FROM bought;
         INSERT INTO refunds (tenant_id, order_id, attempt_id, amount_minor, currency, status, created_by)
         SELECT {t}, id, id, 20000, 'CZK', 'succeeded', 'boss' FROM bought WHERE number = 1;";
    c.sql(
        &c.shop,
        &format!(
            "INSERT INTO customers (id, tenant_id, email, name, phone, locale, created_at) VALUES
                 ('0197a8b2-0000-7000-8000-000000000001', {{t}}, 'anna@example.test', 'Anna Nováková', '+420777000001', 'cs', '2026-06-30T21:59:59Z'),
                 ('0197a8b2-0000-7000-8000-000000000002', {{t}}, 'boris@example.test', '=1+1', NULL, 'sk-SK', '2026-06-30T22:00:00Z'),
                 ('0197a8b2-0000-7000-8000-000000000003', {{t}}, 'cyril@example.test', NULL, NULL, 'en', '2026-09-01T10:00:00Z');
             CREATE TEMP TABLE bought ON COMMIT DROP AS SELECT platform.uuid_v7() AS id, v.* FROM (VALUES
                 (1::bigint, 'anna@example.test', 'CZK', 100000::bigint, '2026-07-01T10:00:00Z'),
                 (2, 'anna@example.test', 'CZK', 50000, '2026-08-31T21:59:59Z'),
                 (3, 'boris@example.test', 'EUR', 4990, '2026-08-31T22:00:00Z'))
                 v(number, email, currency, total, placed_at);
             {order}
             INSERT INTO subscribers (tenant_id, email, status, locale, market_id, customer_id,
                 requested_at, confirmed_at, text_version, source, unsubscribed_at)
             SELECT {{t}}, v.email, v.status, v.locale, {{cz}}, c.id, v.at::timestamptz,
                 v.confirmed::timestamptz, '2026-10-16', v.source, v.gone::timestamptz
             FROM (VALUES
                 ('anna@example.test', 'subscribed', 'cs', '2026-06-30T20:00:00Z', '2026-06-30T21:59:59Z', 'form', NULL),
                 ('boris@example.test', 'unsubscribed', 'sk', '2026-06-30T20:00:00Z', '2026-06-30T22:00:00Z', 'resubscribe', '2026-07-05T08:00:00Z'),
                 ('+42@example.test', 'pending', 'cs', '2026-07-02T20:00:00Z', NULL, 'import', NULL))
                 v(email, status, locale, at, confirmed, source, gone)
             LEFT JOIN customers c ON c.email = v.email"
        ),
    )
    .await;
    c.sql(
        &c.other,
        "INSERT INTO customers (tenant_id, email, locale) VALUES ({t}, 'nobody@example.test', 'cs');
         INSERT INTO subscribers (tenant_id, email, locale, market_id, text_version, source)
         VALUES ({t}, 'nobody@example.test', 'cs', {cz}, '2026-10-16', 'form')",
    )
    .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn customers_are_filtered_by_who_they_are_and_what_they_bought(db: PgPool) {
    let c = setup(db).await;
    people(&c).await;
    let (anna, boris, cyril) = (
        "anna@example.test",
        "boris@example.test",
        "cyril@example.test",
    );
    for (query, expected) in [
        ("", vec![anna, boris, cyril]),
        ("q=Nov%C3%A1k", vec![anna]),
        ("signed_up_from=2026-07-01", vec![boris, cyril]),
        ("signed_up_to=2026-06-30", vec![anna]),
        ("locale=sk", vec![boris]),
        ("locale=sk&locale=en", vec![boris, cyril]),
        ("bought=true", vec![anna, boris]),
        ("bought=false", vec![cyril]),
        ("last_order_to=2026-08-31", vec![anna]),
        ("last_order_from=2026-09-01", vec![boris]),
        ("orders_min=2", vec![anna]),
        ("orders_max=1", vec![boris, cyril]),
        ("orders_min=1&orders_max=1", vec![boris]),
        ("currency=CZK&spent_min=130000&spent_max=130000", vec![anna]),
        ("currency=CZK&spent_min=130001", vec![]),
        ("currency=EUR&spent_max=5000", vec![boris]),
        ("newsletter=true", vec![anna]),
        ("newsletter=false", vec![boris, cyril]),
        ("newsletter=false&bought=true&locale=sk", vec![boris]),
    ] {
        assert_eq!(
            c.shown("customers", "email", query).await,
            expected,
            "{query}"
        );
    }
    assert_eq!(
        c.refused("customers?spent_min=1").await,
        "currency_required"
    );
    assert_eq!(c.refused("customers?locale=xx").await, "invalid_query");
    assert_eq!(c.refused("customers?limit=0").await, "invalid_limit");
}

#[sqlx::test(migrations = "../../migrations")]
async fn customers_leave_as_a_file_in_plain_words(db: PgPool) {
    let c = setup(db).await;
    people(&c).await;
    assert_eq!(
        c.file("customers", "cs", json!({})).await,
        [
            "Jméno;E-mail;Telefon;Jazyk;Zákazníkem od;Počet objednávek;Poslední objednávka;Celková útrata;Měna;Útrata v dalších měnách;Newsletter",
            ";cyril@example.test;;Angličtina;01.09.2026;0;;;;;Ne",
            "'=1+1;boris@example.test;;Slovenština;01.07.2026;1;01.09.2026;49,90;EUR;;Ne",
            "Anna Nováková;anna@example.test;'+420777000001;Čeština;30.06.2026;2;31.08.2026;1300,00;CZK;;Ano",
        ]
    );
    let sk = c
        .file("customers", "sk", json!({ "newsletter": true }))
        .await;
    assert_eq!(sk.len(), 2);
    assert!(sk[0].starts_with("Meno;E-mail;Telefón;Jazyk;"), "{}", sk[0]);
    assert!(sk[1].ends_with(";Áno"), "{}", sk[1]);
    c.exports_personal_data("customers", "customer.exported", "nov")
        .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn subscribers_are_filtered_by_where_and_when_they_agreed(db: PgPool) {
    let c = setup(db).await;
    people(&c).await;
    let (anna, boris, plus) = (
        "anna@example.test",
        "boris@example.test",
        "+42@example.test",
    );
    let cz = c.shop.cz;
    for (query, expected) in [
        (String::new(), vec![plus, anna, boris]),
        ("status=subscribed".into(), vec![anna]),
        ("status=subscribed&status=pending".into(), vec![plus, anna]),
        ("locale=sk".into(), vec![boris]),
        (format!("market_id={cz}&q=ANNA"), vec![anna]),
        (format!("market_id={}", c.shop.sk), vec![]),
        ("source=import".into(), vec![plus]),
        ("source=form&source=resubscribe".into(), vec![anna, boris]),
        ("confirmed_from=2026-07-01".into(), vec![boris]),
        ("confirmed_to=2026-06-30".into(), vec![anna]),
    ] {
        assert_eq!(
            c.shown("subscribers", "email", &query).await,
            expected,
            "{query}"
        );
    }
    let (_, page) = c.get("subscribers?status=pending&source=import").await;
    assert_eq!(page["by_status"], json!({ "pending": 1 }));
}

#[sqlx::test(migrations = "../../migrations")]
async fn subscribers_leave_with_their_whole_consent(db: PgPool) {
    let c = setup(db).await;
    people(&c).await;
    let file = c.file("subscribers", "cs", json!({})).await;
    assert_eq!(
        file[0],
        "E-mail;Stav;Jazyk;Trh;Zákaznický účet;Přihlášení;Potvrzení;Způsob;Verze textu souhlasu;Odhlášení"
    );
    assert_eq!(file.len(), 4);
    let row = |email: &str| file.iter().find(|l| l.contains(email)).unwrap().clone();
    let market = testkit_market(&c).await;
    assert_eq!(
        row("anna@"),
        format!(
            "anna@example.test;Odebírá;Čeština;{market};Ano;30.06.2026 22:00:00;30.06.2026 23:59:59;V obchodě;'2026-10-16;"
        )
    );
    assert!(row("'+42@").contains(";Čeká na potvrzení;"));
    assert!(row("boris@").ends_with(";05.07.2026 10:00:00"));
    c.exports_personal_data("subscribers", "subscriber.export", "anna")
        .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_old_confirmation_does_not_count_for_a_new_request(db: PgPool) {
    let c = setup(db).await;
    c.sql(
        &c.shop,
        "INSERT INTO subscribers (tenant_id, email, status, locale, market_id, requested_at,
             confirmed_at, text_version, source, unsubscribed_at)
         SELECT {t}, v.email, v.status, 'cs', {cz}, v.at::timestamptz, '2026-06-01T10:00:00Z',
             '2026-10-16', v.source, v.gone::timestamptz
         FROM (VALUES
             ('again@example.test', 'pending', '2026-08-01T10:00:00Z', 'resubscribe', '2026-07-01T10:00:00Z'),
             ('left@example.test', 'unsubscribed', '2026-08-01T10:00:00Z', 'resubscribe', '2026-08-02T10:00:00Z'),
             ('stays@example.test', 'unsubscribed', '2026-06-01T09:00:00Z', 'form', '2026-07-01T10:00:00Z'),
             ('imported@example.test', 'subscribed', '2026-08-01T10:00:00Z', 'form', NULL))
             v(email, status, at, source, gone)",
    )
    .await;
    let confirmed = vec!["imported@example.test", "stays@example.test"];
    for query in ["confirmed_from=2026-06-01", "confirmed_to=2026-06-01"] {
        assert_eq!(
            c.shown("subscribers", "email", query).await,
            confirmed,
            "{query}"
        );
    }
    let (_, page) = c.get("subscribers").await;
    let file = c.file("subscribers", "cs", json!({})).await;
    for row in page["items"].as_array().unwrap() {
        let email = row["email"].as_str().unwrap();
        let counts = confirmed.contains(&email);
        assert_eq!(row["confirmed_at"].is_string(), counts, "{email}");
        let line = file.iter().find(|l| l.contains(email)).unwrap();
        assert_eq!(line.contains(";01.06.2026 12:00:00;"), counts, "{line}");
    }
}

async fn testkit_market(c: &Lists) -> String {
    let (_, markets) = c.get("markets").await;
    let markets = markets["items"].as_array().unwrap();
    let cz = markets.iter().find(|m| m["id"] == json!(c.shop.cz));
    cz.unwrap()["name"].as_str().unwrap().to_owned()
}
