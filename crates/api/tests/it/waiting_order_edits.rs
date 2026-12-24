use axum::http::StatusCode;
use commerce::invoicing::Issued;
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, last_attempt, lines, setup};

impl Ctx {
    async fn ask_for_more(&self, id: Uuid, changes: &Value) -> Value {
        let (status, shown) = self.preview(id, changes).await;
        assert_eq!(status, StatusCode::OK, "{shown}");
        let key = Uuid::now_v7().to_string();
        let (status, body) = self.confirm(id, changes, &shown, &key).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, shown);
        self.order(id).await
    }

    async fn emailed_page(&self) -> String {
        let text: String = sqlx::query_scalar(
            "SELECT body_text FROM email_messages WHERE template = 'order_change_due'
             ORDER BY created_at DESC LIMIT 1",
        )
        .fetch_one(&mut *self.tx().await)
        .await
        .unwrap();
        let token = &text.split("/o/").nth(1).unwrap()[..64];
        format!("/storefront/v1/orders/{token}")
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_added_item_of_a_paid_card_order_waits_until_the_customer_pays_from_the_email(
    db: PgPool,
) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let before = c.order(id).await;
    let invoice = c.documents(id).await;
    let (status, shown) = c.preview(id, &c.one_more()).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["due"]["amount_minor"], 14_900);
    assert_eq!(shown["days_to_pay"], 7);

    let waiting = c.ask_for_more(id, &c.one_more()).await;
    assert_eq!(waiting["order"]["lines"], before["order"]["lines"]);
    assert_eq!(waiting["order"]["total"]["amount_minor"], 35_700);
    assert_eq!(waiting["order"]["payment"]["status"], "paid");
    let change = &waiting["order"]["payment"]["change"];
    assert_eq!(change["difference"]["amount_minor"], 14_900);
    assert_eq!(change["new_total"]["amount_minor"], 50_600);
    assert_eq!(change["added"][0]["quantity"], 1);
    assert_eq!(c.reserved().await, [1, 2]);
    assert_eq!(c.documents(id).await, invoice);

    let page = c.emailed_page().await;
    let (_, view, _) = c.pay.sf(Call::get(&page)).await;
    assert_eq!(view["payment"]["can_pay"], true, "{view}");
    let attempt = last_attempt(&waiting);
    let init = format!("{page}/payment-attempts/{attempt}/init");
    let (status, body, _) = c.pay.sf(Call::post(&init, json!({}))).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    c.stripe_reports_success(attempt).await;
    c.stripe_reports_success(attempt).await;

    let after = c.order(id).await;
    assert_eq!(after["order"]["payment"]["change"], Value::Null);
    assert_eq!(after["order"]["exception"], Value::Null);
    assert_eq!(after["order"]["total"]["amount_minor"], 50_600);
    assert_eq!(lines(&after).len(), 3);
    assert_eq!(c.reserved().await, [1, 2]);
    assert!(matches!(c.issue(id).await, Issued::New(_)));
    assert!(matches!(c.issue(id).await, Issued::Existing(_)));
    let documents = c.documents(id).await;
    assert_eq!(documents[0], invoice[0]);
    assert_eq!(documents[1].totals.gross_minor, 14_900);
    c.documents_add_up(id).await;
}
