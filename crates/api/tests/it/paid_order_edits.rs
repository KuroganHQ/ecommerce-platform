use axum::http::StatusCode;
use commerce::invoicing::document::{Document, DocumentKind};
use commerce::invoicing::{self, Issued};
use commerce::payments::{self, MethodKind, Outcome};
use serde_json::{Value, json};
use sqlx::PgPool;
use uuid::Uuid;

use crate::common::*;
use crate::order_edits::{Ctx, Placed, last_attempt, line_id, lines, setup};
use crate::payment_providers::payment;
use crate::paypal_stand_in::Capture;

impl Ctx {
    pub(crate) async fn sell(&self, method: &str) -> Uuid {
        self.sell_with(method, self.one_more()).await
    }

    pub(crate) async fn sell_with(&self, method: &str, more: Value) -> Uuid {
        *self.stripe.refunds_are.lock().unwrap() = "succeeded";
        let placed = self.place(method).await;
        let id = placed.id;
        self.change(id, more).await;
        self.pay(&placed).await;
        assert!(matches!(self.issue(id).await, Issued::New(_)));
        id
    }

    async fn pay(&self, placed: &Placed) {
        let order = self.order(placed.id).await;
        let attempt = last_attempt(&order);
        let method = order["order"]["payment"]["method"].as_str().unwrap();
        if MethodKind::parse(method).unwrap().is_online() {
            let (status, body) = self.open_form(placed, attempt).await;
            assert_eq!(status, StatusCode::OK, "{body}");
        }
        if method == "paypal" {
            let order = self.order(placed.id).await;
            let paid = payment(&order);
            let id = paid["provider_ref"].as_str().unwrap();
            self.paypal.captures_will(Capture::Completes);
            self.paypal.customer_agrees(id);
            self.paypal_writes(attempt, id).await;
            return;
        }
        let mut tx = self.tx().await;
        payments::apply_outcome(&mut tx, attempt, Outcome::Succeeded, "t")
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    pub(crate) async fn issue(&self, id: Uuid) -> Issued {
        let rates = invoicing::Rates {
            http: reqwest::Client::new(),
            url: "http://127.0.0.1:1/cnb".into(),
            ecb_url: "http://127.0.0.1:1/ecb".into(),
        };
        let (db, tenant) = (&self.pay.runtime, self.pay.shop.tenant);
        invoicing::issue(db, &rates, tenant, id, chrono::Utc::now())
            .await
            .unwrap()
    }

    pub(crate) async fn documents(&self, id: Uuid) -> Vec<Document> {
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

pub(crate) fn without(order: &Value, line: usize) -> Value {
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

pub(crate) const IBAN: &str = "CZ6508000000192000145399";

pub(crate) type Rate = (String, i64, i64);

impl Ctx {
    pub(crate) async fn sums(&self, id: Uuid) -> (Vec<Rate>, Vec<Rate>) {
        let mut documented = std::collections::BTreeMap::<String, (i64, i64)>::new();
        for r in self.documents(id).await.iter().flat_map(|d| &d.vat_recap) {
            let sum = documented.entry(r.rate.to_string()).or_default();
            *sum = (sum.0 + r.gross_minor, sum.1 + r.vat_minor);
        }
        let ordered: Vec<Rate> = sqlx::query_as(
            "SELECT r->>'tax_rate', (r->>'gross_minor')::bigint, (r->>'vat_minor')::bigint
             FROM orders, jsonb_array_elements(vat_recap) r WHERE id = $1 ORDER BY 1",
        )
        .bind(id)
        .fetch_all(&mut *self.tx().await)
        .await
        .unwrap();
        let documented = documented.into_iter().filter(|(_, sum)| *sum != (0, 0));
        (documented.map(|(r, (g, v))| (r, g, v)).collect(), ordered)
    }

    pub(crate) async fn documents_add_up(&self, id: Uuid) {
        let (documented, ordered) = self.sums(id).await;
        assert_eq!(documented, ordered);
    }

    pub(crate) async fn change_paid(&self, id: Uuid, changes: Value) -> Value {
        let (status, shown) = self.preview(id, &changes).await;
        assert_eq!(status, StatusCode::OK, "{shown}");
        let url = format!("/admin/v1/orders/{id}/edits");
        let body = json!({"changes": changes, "confirmation": shown["confirmation"],
                          "iban": IBAN});
        let call = Call::post(&url, body).key(shown["confirmation"].as_str().unwrap());
        let (status, body) = self.pay.admin(call, &self.pay.owner).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body, shown);
        shown
    }

    pub(crate) async fn as_owner(&self, path: &str, body: Value) -> (StatusCode, Value) {
        let call = Call::post(path, body);
        self.pay.admin(call, &self.pay.owner).await
    }

    pub(crate) async fn refunds(&self, id: Uuid) -> Vec<(i64, String)> {
        let order = self.order(id).await;
        let refunds = order["refunds"].as_array().unwrap().iter().map(|r| {
            let status = r["status"].as_str().unwrap().to_owned();
            (r["amount"]["amount_minor"].as_i64().unwrap(), status)
        });
        refunds.collect()
    }

    pub(crate) async fn withdraw_everything(&self, id: Uuid) -> String {
        for sql in [
            "UPDATE orders SET status = 'delivered' WHERE id = $1",
            "INSERT INTO shipments (tenant_id, order_id, carrier, status, shipped_at, created_by)
             SELECT tenant_id, id, 'packeta_home', 'delivered', now(), 't' FROM orders WHERE id = $1",
            "WITH w AS (
                 INSERT INTO withdrawals (tenant_id, order_id, email, locale, channel,
                     declaration, refund_due_at)
                 SELECT tenant_id, id, email, locale, 'web', 'd', now() FROM orders WHERE id = $1
                 RETURNING id, tenant_id, order_id)
             INSERT INTO return_lines (tenant_id, withdrawal_id, order_line_id, quantity, status)
             SELECT w.tenant_id, w.id, l.id, l.quantity, 'approved'
             FROM w JOIN order_lines l ON l.order_id = w.order_id",
        ] {
            self.sql(sql, id).await;
        }
        let withdrawal = self.order(id).await["withdrawals"][0]["id"].clone();
        format!("/admin/v1/withdrawals/{}", withdrawal.as_str().unwrap())
    }

    pub(crate) fn swap(&self, order: &Value, line: usize, to: usize) -> Value {
        let mut swap = without(order, line);
        swap["add"] = json!([{"variant_id": self.pay.shop.variants[to], "quantity": 1}]);
        swap
    }
}

pub(crate) fn shown_documents(shown: &Value) -> Vec<(&str, i64)> {
    let documents = shown["documents"].as_array().unwrap().iter();
    documents
        .map(|d| {
            let total = d["total"]["amount_minor"].as_i64().unwrap();
            (d["kind"].as_str().unwrap(), total)
        })
        .collect()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_cheaper_swap_of_a_paid_transfer_gets_two_documents_and_a_refund_by_hand(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("bank_transfer").await;
    c.price(0, 9_900).await;
    c.sql(
        "INSERT INTO product_tax_categories (tenant_id, product_id, country, code)
         SELECT DISTINCT tenant_id, product_id, 'CZ', 'reduced' FROM order_lines WHERE order_id = $1
         ON CONFLICT (tenant_id, product_id, country) DO UPDATE SET code = 'reduced'",
        id,
    )
    .await;
    let before = c.order(id).await;
    let issued = c.documents(id).await;
    let shown = c.change_paid(id, c.swap(&before, 1, 0)).await;
    assert_eq!(shown["old_total"]["amount_minor"], 35_700);
    assert_eq!(shown["new_total"]["amount_minor"], 30_700);
    assert_eq!(shown["difference"]["amount_minor"], -5_000);
    assert_eq!(shown["refund"]["amount_minor"], 5_000);
    let documents = [("credit_note", -14_900), ("invoice", 9_900)];
    assert_eq!(shown_documents(&shown), documents);
    assert_eq!(shown["documents"][0]["corrects"], json!(issued[0].number));

    assert!(matches!(c.issue(id).await, Issued::New(_)));
    assert!(matches!(c.issue(id).await, Issued::Existing(_)));
    let after = c.documents(id).await;
    assert_eq!(after[0], issued[0]);
    assert_eq!(after[1].reason.as_deref(), Some("změna objednávky"));
    let [added] = &after[2].lines[..] else {
        panic!("{:?}", after[2]);
    };
    assert_eq!((added.quantity, added.gross_minor), (1, 9_900));
    assert_eq!(after[2].vat_recap[0].rate.to_string(), "12");
    assert_eq!(
        after[2].taxable_supply_date,
        invoicing::prague::date(chrono::Utc::now())
    );
    c.documents_add_up(id).await;
    assert_eq!(c.sums(id).await.0.len(), 2);

    let order = c.order(id).await;
    assert_eq!(order["refunds"][0]["iban"], IBAN);
    assert_eq!(c.refunds(id).await, [(5_000, "succeeded".into())]);
    assert_eq!(order["order"]["payment"]["status"], "partially_refunded");
    assert_eq!(c.reserved().await, [2, 0]);
    let emails = c.emails().await;
    let (_, _, text) = emails.last().unwrap();
    assert!(text.contains("Zpět dostanete 50,00"), "{text}");
    assert!(text.contains(IBAN), "{text}");
    assert!(text.contains("307,00"), "{text}");
    assert!(!text.contains("Variabilní symbol"), "{text}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn staff_swap_a_paid_item_for_the_same_money_but_only_an_admin_gives_money_back(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    c.price(1, 12_900).await;
    let before = c.order(id).await;
    let cheaper = without(&before, 0);
    let (_, shown) = c.preview(id, &cheaper).await;
    let (status, body) = c.confirm(id, &cheaper, &shown, "k").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(body["code"], "insufficient_role");
    assert_eq!(c.order(id).await, before);

    let after = c.change(id, c.swap(&before, 0, 1)).await;
    assert_eq!(after["order"]["payment"]["status"], "paid");
    assert_eq!(after["order"]["total"]["amount_minor"], 35_700);
    assert_eq!(c.reserved().await, [0, 2]);
    assert!(c.stripe.refunds.lock().unwrap().is_empty());
    assert_eq!(c.refunds(id).await, []);
    c.issue(id).await;
    assert_eq!(c.documents(id).await.len(), 3);
    c.documents_add_up(id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn confirming_a_refund_twice_pays_once(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    let changes = without(&c.order(id).await, 1);
    let (_, shown) = c.preview(id, &changes).await;
    let owner = &c.pay.owner;
    let (first, second) = tokio::join!(
        c.confirm_as(owner, id, &changes, &shown, "same"),
        c.confirm_as(owner, id, &changes, &shown, "same")
    );
    assert_eq!(first, (StatusCode::OK, shown.clone()));
    assert_eq!(second, first);
    let (status, _) = c.confirm_as(owner, id, &changes, &shown, "other").await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(c.stripe.refunds.lock().unwrap().len(), 1);
    assert_eq!(c.refunds(id).await, [(14_900, "succeeded".into())]);
    assert_eq!(c.documents(id).await.len(), 2);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_second_change_and_a_cancellation_credit_the_invoice_each_piece_is_on(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    c.price(0, 9_900).await;
    let swap = c.swap(&c.order(id).await, 1, 0);
    c.change_paid(id, swap).await;
    c.refused(
        id,
        &without(&c.order(id).await, 0),
        StatusCode::CONFLICT,
        "invoice_pending",
    )
    .await;
    c.issue(id).await;
    let order = c.order(id).await;
    assert_eq!(lines(&order), [[1, 12_900, 12_900], [1, 9_900, 9_900]]);
    c.price(1, 9_000).await;
    let shown = c.change_paid(id, c.swap(&order, 1, 1)).await;
    let second_invoice = c.documents(id).await[2].number.clone();
    assert_eq!(shown["documents"][0]["corrects"], json!(second_invoice));
    c.issue(id).await;
    c.documents_add_up(id).await;

    let (status, body) = c
        .as_owner(&format!("/admin/v1/orders/{id}/cancel"), json!({}))
        .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let documents = c.documents(id).await;
    let totals: Vec<i64> = documents.iter().map(|d| d.totals.gross_minor).collect();
    assert_eq!(
        totals,
        [35_700, -14_900, 9_900, -9_900, 9_000, -20_800, -9_000]
    );
    let corrected: Vec<_> = documents[5..].iter().map(|d| &d.original).collect();
    assert_eq!(corrected[0].as_ref().unwrap().number, documents[0].number);
    assert_eq!(corrected[1].as_ref().unwrap().number, documents[4].number);
    let paid_back: i64 = c.refunds(id).await.iter().map(|r| r.0).sum();
    assert_eq!(paid_back, 35_700);
    assert_eq!(c.order(id).await["order"]["payment"]["status"], "refunded");
    assert_eq!(c.reserved().await, [0, 0]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_later_withdrawal_returns_only_what_is_left(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    c.change_paid(id, without(&c.order(id).await, 1)).await;
    let url = c.withdraw_everything(id).await;
    let (status, body) = c.as_owner(&format!("{url}/receive"), json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["amount"]["amount_minor"], 20_800);
    let (status, body) = c.as_owner(&format!("{url}/refund"), json!({})).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(body["plan"]["amount"]["amount_minor"], 20_800);
    let documents = c.documents(id).await;
    let totals: Vec<i64> = documents.iter().map(|d| d.totals.gross_minor).collect();
    assert_eq!(totals, [35_700, -14_900, -20_800]);
}

#[sqlx::test(migrations = "../../migrations")]
async fn pieces_refunded_before_a_change_stay_refunded_once(db: PgPool) {
    let c = setup(db).await;
    *c.stripe.refunds_are.lock().unwrap() = "succeeded";
    let placed = c.place("stripe").await;
    let id = placed.id;
    let three_more = json!({"add": [{"variant_id": c.pay.shop.variants[1], "quantity": 3}]});
    c.change(id, three_more).await;
    c.pay(&placed).await;
    c.issue(id).await;
    let line = line_id(&c.order(id).await, 1).clone();
    let url = format!("/admin/v1/orders/{id}/refunds");
    let one = json!({"lines": [{"order_line_id": line, "quantity": 1}]});
    assert_eq!(c.as_owner(&url, one).await.0, StatusCode::CREATED);

    let keep = |n: i32| json!({"lines": [{"order_line_id": line, "quantity": n}]});
    c.refused(id, &keep(0), StatusCode::CONFLICT, "already_refunded")
        .await;
    let shown = c.change_paid(id, keep(1)).await;
    assert_eq!(shown["refund"]["amount_minor"], 29_800);
    assert_eq!(shown_documents(&shown), [("credit_note", -29_800)]);
    let documents = c.documents(id).await;
    let totals: Vec<i64> = documents.iter().map(|d| d.totals.gross_minor).collect();
    assert_eq!(totals, [65_500, -14_900, -29_800]);
    let total = c.order(id).await["order"]["total"]["amount_minor"].clone();
    assert_eq!(total, 35_700);
    let (documented, ordered) = c.sums(id).await;
    let (rate, gross, vat) = ordered[0].clone();
    assert_eq!(documented, [(rate, gross - 14_900, vat - 2_586)]);
    let (_, _, text) = c.emails().await.pop().unwrap();
    assert!(text.contains("Zpět dostanete 298,00"), "{text}");
    assert!(text.contains("Celkem: 357,00"), "{text}");
    let (_, rest) = c
        .as_owner(&format!("{url}/preview"), json!({"shipping": true}))
        .await;
    assert_eq!(rest["amount"]["amount_minor"], 7_900);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_change_stands_when_the_payout_waits_or_fails_and_staff_pay_it_again(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    *c.stripe.refunds_are.lock().unwrap() = "";
    c.change_paid(id, without(&c.order(id).await, 1)).await;
    let order = c.order(id).await;
    assert_eq!(order["refunds"][0]["status"], "pending");
    assert_eq!(order["order"]["total"]["amount_minor"], 20_800);
    c.price(1, 9_900).await;
    let next = c.swap(&order, 0, 1);
    c.refused(id, &next, StatusCode::CONFLICT, "refund_pending")
        .await;
    let retry = |order: &Value, n: usize| {
        let refund = order["refunds"][n]["id"].as_str().unwrap();
        format!("/admin/v1/refunds/{refund}/retry")
    };
    *c.stripe.refunds_are.lock().unwrap() = "failed";
    let (_, body) = c.as_owner(&retry(&order, 0), json!({})).await;
    assert_eq!(body["status"], "failed", "{body}");
    assert_eq!(c.order(id).await["order"]["payment"]["status"], "paid");

    *c.stripe.refunds_are.lock().unwrap() = "succeeded";
    let (status, body) = c.as_owner(&retry(&order, 0), json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let refunds = [(14_900, "failed".into()), (14_900, "succeeded".into())];
    assert_eq!(c.refunds(id).await, refunds);
    assert_eq!(c.preview(id, &next).await.0, StatusCode::OK);
    assert_eq!(c.documents(id).await.len(), 2);
    c.documents_add_up(id).await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_shop_without_vat_credits_exactly_what_was_paid(db: PgPool) {
    let c = setup(db).await;
    let mut tx = c.tx().await;
    sqlx::query("UPDATE tax_profiles SET vat_payer = false, vat_id = NULL")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let id = c.sell("stripe").await;
    c.change_paid(id, without(&c.order(id).await, 1)).await;
    let documents = c.documents(id).await;
    let totals = documents
        .iter()
        .map(|d| (d.totals.gross_minor, d.totals.vat_minor));
    assert_eq!(totals.collect::<Vec<_>>(), [(35_700, 0), (-14_900, 0)]);
    assert!(documents.iter().all(|d| d.vat_recap.is_empty()));
}

#[sqlx::test(migrations = "../../migrations")]
async fn sales_figures_count_a_change_once(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("stripe").await;
    c.sql("UPDATE orders SET locale = 'en' WHERE id = $1", id)
        .await;
    c.change_paid(id, without(&c.order(id).await, 1)).await;
    let (_, _, text) = c.emails().await.pop().unwrap();
    assert!(text.contains("You get CZK\u{a0}149.00 back"), "{text}");
    assert_eq!(
        c.documents(id).await[1].reason.as_deref(),
        Some("order changed")
    );
    let line = line_id(&c.order(id).await, 0).clone();
    let today = commerce::invoicing::prague::date(chrono::Utc::now());
    let url = format!("/admin/v1/analytics/dashboard?from={today}&to={today}");
    let revenue = async || {
        let (status, d) = c.pay.admin(Call::get(&url), &c.pay.owner).await;
        assert_eq!(status, StatusCode::OK, "{d}");
        let daily = d["daily_sales"][0]["revenue_minor"].as_i64().unwrap();
        (d["sales"][0]["revenue_minor"].as_i64().unwrap(), daily)
    };
    assert_eq!(revenue().await, (20_800, 20_800));
    let one = json!({"lines": [{"order_line_id": line, "quantity": 1}]});
    let (status, body) = c
        .as_owner(&format!("/admin/v1/orders/{id}/refunds"), one)
        .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    assert_eq!(revenue().await, (7_900, 7_900));
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_paid_order_refuses_what_a_change_cannot_settle(db: PgPool) {
    let c = setup(db).await;
    let placed = c.place("bank_transfer").await;
    let id = placed.id;
    c.change(id, c.one_more()).await;
    c.pay(&placed).await;
    let changes = without(&c.order(id).await, 1);
    let conflict = StatusCode::CONFLICT;
    c.refused(id, &changes, conflict, "invoice_pending").await;
    c.issue(id).await;
    c.sql(
        "UPDATE orders SET payment_expires_at = now() - interval '1 day' WHERE id = $1",
        id,
    )
    .await;
    assert_eq!(c.preview(id, &changes).await.0, StatusCode::OK);
    let label = "INSERT INTO shipments (tenant_id, order_id, carrier, status, created_by)
         SELECT tenant_id, id, 'packeta_home', 'label_created', 't' FROM orders WHERE id = $1";
    c.sql(label, id).await;
    c.refused(id, &changes, conflict, "label_exists").await;
    let cancelled = "UPDATE shipments SET status = 'cancelled' WHERE order_id = $1";
    c.sql(cancelled, id).await;
    assert_eq!(c.preview(id, &changes).await.0, StatusCode::OK);
    c.sql(
        "UPDATE orders SET payment_status = 'refunded' WHERE id = $1",
        id,
    )
    .await;
    c.refused(id, &changes, conflict, "order_refunded").await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn equal_added_items_are_one_line_and_their_number_is_limited(db: PgPool) {
    let c = setup(db).await;
    let id = c.place("bank_transfer").await.id;
    let piece = json!({"variant_id": c.pay.shop.variants[1], "quantity": 1});
    let (status, shown) = c.preview(id, &json!({"add": [piece, piece]})).await;
    assert_eq!(status, StatusCode::OK, "{shown}");
    assert_eq!(shown["added"].as_array().unwrap().len(), 1);
    assert_eq!(shown["added"][0]["quantity"], 2);
    let many: Vec<Value> = (0..101)
        .map(|_| json!({"variant_id": Uuid::now_v7(), "quantity": 1}))
        .collect();
    let unprocessable = StatusCode::UNPROCESSABLE_ENTITY;
    c.refused(id, &json!({"add": many}), unprocessable, "too_many_lines")
        .await;
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refunded_order_is_cancelled_only_after_its_last_invoice_and_ends_at_zero(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("bank_transfer").await;
    c.sql(
        "INSERT INTO bank_transactions (id, tenant_id, bank_account_id, attempt_id, bank_tx_id,
             booked_on, amount_minor, currency, source, raw, status)
         SELECT gen_random_uuid(), a.tenant_id, b.id, a.id, 'short', current_date, 10000, 'CZK',
             'camt053', '{}', 'matched'
         FROM payment_attempts a JOIN bank_accounts b ON b.tenant_id = a.tenant_id
         WHERE a.order_id = $1",
        id,
    )
    .await;
    c.price(0, 100).await;
    let swap = c.swap(&c.order(id).await, 1, 0);
    let shown = c.change_paid(id, swap).await;
    assert_eq!(shown["refund"]["amount_minor"], 10_000);
    assert_eq!(c.order(id).await["order"]["payment"]["status"], "refunded");

    let cancel = format!("/admin/v1/orders/{id}/cancel");
    let (status, body) = c.as_owner(&cancel, json!({})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["code"], "invoice_pending");
    assert!(matches!(c.issue(id).await, Issued::New(_)));
    let (status, body) = c.as_owner(&cancel, json!({})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(matches!(c.issue(id).await, Issued::Existing(_)));
    let totals = c.documents(id).await;
    let left: i64 = totals.iter().map(|d| d.totals.gross_minor).sum();
    assert_eq!(left, 0);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_transfer_goes_back_only_to_an_account_staff_entered(db: PgPool) {
    let c = setup(db).await;
    let id = c.sell("bank_transfer").await;
    let before = c.order(id).await;
    let changes = without(&before, 1);
    let (_, shown) = c.preview(id, &changes).await;
    assert_eq!(shown["needs_iban"], true);
    let url = format!("/admin/v1/orders/{id}/edits");
    for (iban, code) in [
        (Value::Null, "iban_required"),
        (json!(" "), "iban_required"),
        (json!("CZ00"), "invalid_iban"),
    ] {
        let body = json!({"changes": changes, "confirmation": shown["confirmation"], "iban": iban});
        let key = Uuid::now_v7().to_string();
        let call = Call::post(&url, body).key(&key);
        let (status, body) = c.pay.admin(call, &c.pay.owner).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["code"], code);
    }
    assert_eq!(c.order(id).await, before);

    c.price(1, 12_900).await;
    let (_, same) = c.preview(id, &c.swap(&before, 0, 1)).await;
    assert_eq!(same["needs_iban"], false);
    let card = c.sell("stripe").await;
    let (_, card) = c.preview(card, &without(&c.order(card).await, 1)).await;
    assert_eq!(card["needs_iban"], false);
}
