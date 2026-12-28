use axum::http::StatusCode;
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;

use crate::common::*;
use crate::lists::{Lists, setup};

impl Lists {
    async fn issued(&self, shop: &Shop, number: &str, day: &str) {
        let order = testkit::storefront::raw_order(
            &self.runtime,
            shop,
            shop.cz,
            "CZK",
            48_700,
            1,
            "confirmed",
        )
        .await;
        let mut document: Value = serde_json::from_str(include_str!(
            "../../../commerce/tests/golden/invoice-prepaid-czk.json"
        ))
        .unwrap();
        document["number"] = json!(number);
        document["issued_on"] = json!(day);
        let document = document.to_string().replace('\'', "''");
        self.sql(
            shop,
            &format!(
                "INSERT INTO invoice_series (tenant_id, kind, year, prefix)
                 VALUES ({{t}}, 'invoice', 2026, 'FV') ON CONFLICT DO NOTHING;
                 INSERT INTO invoices (tenant_id, series_id, kind, number, order_id, issued_on,
                     taxable_supply_date, due_on, currency, vat_payer, document, total_minor,
                     created_by)
                 SELECT {{t}}, id, 'invoice', '{number}', '{order}', '{day}', '{day}', '{day}',
                     'CZK', true, '{document}', 48700, 'test' FROM invoice_series;"
            ),
        )
        .await;
    }

    async fn pohoda(
        &self,
        shop: &Shop,
        claims: &Value,
        from: &str,
        to: &str,
    ) -> (StatusCode, String, axum::response::Response) {
        Call::post(
            "/admin/v1/invoices/pohoda",
            json!({ "from": from, "to": to }),
        )
        .tenant(shop.tenant)
        .token(&sign(claims))
        .send_text(&self.s)
        .await
    }
}

fn numbers(xml: &str) -> Vec<&str> {
    xml.split("checkDuplicity=\"true\">")
        .skip(1)
        .map(|rest| rest.split('<').next().unwrap())
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_invoices_of_a_period_are_one_file_and_the_download_is_logged(db: PgPool) {
    let c = setup(db).await;
    for (number, day) in [
        ("FV202600001", "2026-08-31"),
        ("FV202600002", "2026-09-01"),
        ("FV202600003", "2026-09-30"),
        ("FV202600004", "2026-10-01"),
    ] {
        c.issued(&c.shop, number, day).await;
    }
    c.issued(&c.other, "FV202600077", "2026-09-15").await;
    testkit::staff(&c.runtime, c.other.tenant, "rival", "owner").await;

    let (status, xml, res) = c
        .pohoda(&c.shop, &claims("boss"), "2026-09-01", "2026-09-30")
        .await;
    assert_eq!(status, StatusCode::OK, "{xml}");
    assert_eq!(res.headers()["content-type"], "application/xml");
    assert_eq!(res.headers()["cache-control"], "no-store");
    assert_eq!(
        res.headers()["content-disposition"],
        "attachment; filename=\"pohoda-2026-09-01-2026-09-30.xml\""
    );
    assert_eq!(numbers(&xml), ["FV202600002", "FV202600003"]);
    assert_eq!(
        c.logged("invoice.exported").await,
        json!({ "rows": 2, "from": "2026-09-01", "to": "2026-09-30" })
    );

    let (status, xml, _) = c
        .pohoda(&c.other, &claims("rival"), "2026-01-01", "2026-12-31")
        .await;
    assert_eq!(status, StatusCode::OK, "{xml}");
    assert_eq!(numbers(&xml), ["FV202600077"]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn only_an_admin_who_signed_in_just_now_downloads_the_file(db: PgPool) {
    let c = setup(db).await;
    c.issued(&c.shop, "FV202600001", "2026-09-15").await;
    testkit::staff(&c.runtime, c.other.tenant, "rival", "owner").await;
    let mut stale = claims("boss");
    stale["auth_time"] = json!(now() - 3600);
    for (who, expected) in [
        (claims("clerk"), StatusCode::FORBIDDEN),
        (claims("rival"), StatusCode::FORBIDDEN),
        (stale, StatusCode::UNAUTHORIZED),
        (claims("boss"), StatusCode::OK),
    ] {
        let (status, text, _) = c.pohoda(&c.shop, &who, "2026-09-01", "2026-09-30").await;
        assert_eq!(status, expected, "{text}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_period_without_documents_or_the_wrong_way_round_has_no_file(db: PgPool) {
    let c = setup(db).await;
    c.issued(&c.shop, "FV202600001", "2026-09-15").await;
    for (from, to, code) in [
        ("2026-10-01", "2026-10-31", "no_invoices_in_period"),
        ("2026-09-30", "2026-09-01", "invalid_period"),
    ] {
        let (status, text, _) = c.pohoda(&c.shop, &claims("boss"), from, to).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{text}");
        assert!(text.contains(code), "{text}");
    }
}
