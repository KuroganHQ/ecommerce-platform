use axum::http::StatusCode;
use commerce::invoicing::document::{Document, DocumentKind};
use commerce::invoicing::{self, Issued};
use commerce::payments::{self, Outcome};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, last_attempt, line_id, lines, setup};

impl Ctx {
    /// An order for 12 900 + 14 900 + 7 900 shipping, paid and invoiced.
    async fn sell(&self, method: &str) -> Uuid {
        *self.stripe.refunds_are.lock().unwrap() = "succeeded";
        let id = self.place(method).await.id;
        self.change(id, self.one_more()).await;
        self.pay(id).await;
        assert!(matches!(self.issue(id).await, Issued::New(_)));
        id
    }

    async fn pay(&self, id: Uuid) {
        let attempt = last_attempt(&self.order(id).await);
        let mut tx = self.tx().await;
        payments::apply_outcome(&mut tx, attempt, Outcome::Succeeded, "t")
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn issue(&self, id: Uuid) -> Issued {
        let rates = invoicing::Rates {
            http: reqwest::Client::new(),
            url: "http://127.0.0.1:1/cnb".into(),
        };
        let (db, tenant) = (&self.pay.runtime, self.pay.shop.tenant);
        invoicing::issue(db, &rates, tenant, id, chrono::Utc::now())
            .await
            .unwrap()
    }

    async fn documents(&self, id: Uuid) -> Vec<Document> {
        let rows: Vec<Value> = sqlx::query_scalar(
            "SELECT document FROM invoices WHERE order_id = $1 ORDER BY created_at, id",
        )
        .bind(id)
        .fetch_all(&mut *self.tx().await)
        .await
        .unwrap();
        rows.into_iter()
            .map(|d| serde_json::from_value(d).unwrap())
            .collect()
    }

    async fn confirm_as(
        &self,
        token: &str,
        id: Uuid,
        changes: &Value,
        shown: &Value,
        key: &str,
    ) -> (StatusCode, Value) {
        let body = json!({"changes": changes, "confirmation": shown["confirmation"]});
        let url = format!("/admin/v1/orders/{id}/edits");
        self.pay.admin(Call::post(&url, body).key(key), token).await
    }
}

fn without(order: &Value, line: usize) -> Value {
    json!({"lines": [{"order_line_id": line_id(order, line), "quantity": 0}]})
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_removed_item_of_a_paid_card_order_goes_back_to_the_card_once(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let changes = without(&c.order(id).await, 1);
    let (status, shown) = c.preview(id, &changes).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["new_total"]["amount_minor"], 20_800);

    let (status, body) = c.confirm_as(&c.pay.owner, id, &changes, &shown, "k").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let refunds: Vec<i64> = c.stripe.refunds.lock().unwrap().values().copied().collect();
    assert_eq!(refunds, [14_900]);
    let after = c.order(id).await;
    assert_eq!(lines(&after), [[1, 12_900, 12_900]]);
    assert_eq!(after["order"]["total"]["amount_minor"], 20_800);
    assert_eq!(c.reserved().await, [1, 0]);
    let documents = c.documents(id).await;
    assert_eq!(documents.len(), 2);
    assert_eq!(documents[1].kind, DocumentKind::CreditNote);
    assert_eq!(documents[1].totals.gross_minor, -14_900);
    let original = documents[1].original.as_ref().unwrap();
    assert_eq!(original.number, documents[0].number);
}
