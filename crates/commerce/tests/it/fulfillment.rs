//! WP12 against a real Postgres as the runtime role: invoices per A17 scenario with gapless
//! numbers and immutability, dispatch with stock commit (A13), refunds reversing allocations
//! with credit notes (A15), cancellation, the A19 withdrawal flow, returns to sender, and
//! tenant isolation of the new tables. Carriers are exercised end to end against the mocks
//! (e2e); here the shop ships by personal pickup (no carrier call).

use std::sync::Arc;

use chrono::{DateTime, Utc};
use commerce::analytics::{self, DashboardQuery};
use commerce::carriers::Carriers;
use commerce::cart::{self, NewLine};
use commerce::checkout::{
    self, AddressesInput, CheckoutAddress, ContactInput, Details, PaymentInput, PlaceOrderInput,
    Placer, Settings, ShippingInput,
};
use commerce::checkout_access::{self, ShopOrigin};
use commerce::content::legal::{self, LegalEntity};
use commerce::fulfillment::{self, LabelInput, ShipmentStatus};
use commerce::inventory;
use commerce::invoicing::{self, Issued, Rates, document::RefundLine};
use commerce::orders;
use commerce::payments::bank::{self, BankAccountInput, ResolveAction, ResolveInput};
use commerce::payments::statements::{Statement, StatementLine};
use commerce::payments::{self, MethodKind, Outcome, PaymentMethodInput, Payments};
use commerce::refunds::{self, CancelInput, RefundInput, RefundOutcome};
use commerce::shipping::{self, Carrier, ShippingMethodInput};
use commerce::storefront::{self, Context, PublicUrls};
use commerce::withdrawals::{self, DeclareInput, LinkRequest};
use platform::Error;
use platform::crypto::SecretBox;
use platform::db::{TenantTx, tenant_tx};
use serde_json::{Value, json};
use sqlx::PgPool;
use testkit::storefront::Shop;
use uuid::Uuid;

const ACTOR: &str = "test";

pub(super) fn settings() -> Settings {
    Settings {
        payments: Payments {
            fake: None,
            payu: None,
            tatrapay: None,
            paypal: None,
            besteron: None,
            gopay: None,
            stripe: None,
            secrets: Some(Arc::new(SecretBox::new(&[7; 32]))),
        },
        packeta: None,
    }
}

/// No carrier or ČNB endpoint is reachable: CZK documents need no rate, pickup no carrier.
pub(super) fn rates() -> Rates {
    Rates {
        http: reqwest::Client::new(),
        url: "http://127.0.0.1:1/cnb".into(),
        ecb_url: "http://127.0.0.1:1/ecb".into(),
    }
}

fn carriers() -> Carriers {
    Carriers::new(
        "http://127.0.0.1:1/packeta".into(),
        "http://127.0.0.1:1/validate".into(),
        "http://127.0.0.1:1/ppl".into(),
        "http://127.0.0.1:1/gls".into(),
        "http://127.0.0.1:1/inpost".into(),
        "http://127.0.0.1:1/dpd-cz".into(),
        None,
    )
    .unwrap()
}

pub(super) struct Setup {
    pub(super) shop: Shop,
    pickup: Uuid,
}

async fn ctx(tx: &mut TenantTx, market: Uuid) -> Context {
    let mut ctx = storefront::context(tx, &PublicUrls::default(), market, None, Utc::now())
        .await
        .unwrap();
    ctx.origin = ShopOrigin::parse(&ctx.base_url);
    ctx
}

/// Personal pickup (COD allowed) in CZ, bank transfer and COD, a receiving account and the
/// seller's legal entity.
pub(super) async fn setup(runtime: &PgPool, slug: &str) -> Setup {
    let shop = testkit::storefront::shop(runtime, slug).await;
    let mut tx = tenant_tx(runtime, shop.tenant).await.unwrap();
    let pickup = shipping::create(
        &mut tx,
        ACTOR,
        &ShippingMethodInput {
            market_id: shop.cz,
            carrier: Carrier::PersonalPickup,
            name_i18n: [("cs".to_owned(), "Osobní odběr".to_owned())].into(),
            description_i18n: Default::default(),
            price_minor: 5_000,
            free_over_minor: None,
            weight_tiers: vec![],
            cod_allowed: true,
            cod_fee_minor: 2_000,
            active: true,
            position: 0,
            delivery_days: None,
            counter_recording_confirmed: true,
        },
    )
    .await
    .unwrap()
    .id;
    bank::configure_account(
        &mut tx,
        ACTOR,
        None,
        shop.cz,
        &BankAccountInput {
            iban: Some("CZ6508000000192000145399".into()),
            bic: Some(Some("GIBACZPX".into())),
            account_name: Some("Demo s.r.o.".into()),
            fio_token: None,
            clear_fio_token: false,
            account_id: None,
        },
    )
    .await
    .unwrap();
    for kind in [MethodKind::BankTransfer, MethodKind::Cod] {
        payments::configure(
            &mut tx,
            ACTOR,
            &settings().payments,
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
    legal::put_entity(
        &mut tx,
        ACTOR,
        &LegalEntity {
            company_name: "Demo s.r.o.".into(),
            company_id: "12345678".into(),
            street: "Dlouhá 1".into(),
            city: "Praha".into(),
            postal_code: "110 00".into(),
            country: "CZ".into(),
            email: "shop@example.test".into(),
            ..LegalEntity::default()
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    Setup { shop, pickup }
}

/// Places 2 × variant 0 + 1 × variant 1 in CZ with `kind`; returns (order, attempt).
pub(super) async fn place(runtime: &PgPool, s: &Setup, kind: MethodKind) -> (Uuid, Uuid) {
    let market = s.shop.cz;
    let mut tx = tenant_tx(runtime, s.shop.tenant).await.unwrap();
    let ctx = ctx(&mut tx, market).await;
    let (_, token) = cart::create(&mut tx, &ctx).await.unwrap();
    let c = cart::find(&mut tx, &ctx, &token).await.unwrap();
    for (v, q) in [(s.shop.variants[0], 2), (s.shop.variants[1], 1)] {
        cart::add_line(
            &mut tx,
            &ctx,
            &c,
            &NewLine {
                variant_id: v,
                quantity: q,
            },
        )
        .await
        .unwrap();
    }
    let h = checkout_access::start_handoff(&mut tx, &ctx, &token)
        .await
        .unwrap();
    let checkout_token = checkout_access::redeem_handoff(&mut tx, &ctx, &h)
        .await
        .unwrap()
        .unwrap();
    let c = checkout::set_isolated_details(
        &mut tx,
        &ctx,
        &checkout_token,
        &Details::Contact(ContactInput {
            email: "jana@example.test".into(),
            phone: None,
        }),
    )
    .await
    .unwrap();
    checkout::set_isolated_details(
        &mut tx,
        &ctx,
        &checkout_token,
        &Details::Addresses(Box::new(AddressesInput {
            billing: CheckoutAddress {
                name: "Jana Nováková".into(),
                company: None,
                street: "Dlouhá 12".into(),
                city: "Praha".into(),
                postal_code: "110 00".into(),
                country: "CZ".into(),
                phone: None,
            },
            shipping: None,
            company: None,
        })),
    )
    .await
    .unwrap();
    checkout::set_shipping(
        &mut tx,
        &ctx,
        &c,
        &ShippingInput {
            method_id: s.pickup,
            pickup_point: None,
        },
        None,
    )
    .await
    .unwrap();
    checkout::set_payment(
        &mut tx,
        &ctx,
        &settings(),
        &c,
        &PaymentInput { method: kind },
    )
    .await
    .unwrap();
    let c = checkout_access::open(&mut tx, &ctx, &checkout_token)
        .await
        .unwrap();
    let v = checkout::view(&mut tx, &ctx, &settings(), &c)
        .await
        .unwrap();
    assert!(v.missing.is_empty(), "{:?}", v.missing);
    let placed = checkout::place_order(
        &mut tx,
        &ctx,
        &settings(),
        &checkout_token,
        &Uuid::now_v7().to_string(),
        "hash",
        &PlaceOrderInput {
            version: v.cart.version,
            total_minor: v.totals.total.amount_minor,
            accept_terms: true,
            accept_withdrawal: true,
            email_marketing: false,
            review_invites: false,
            heureka_refused: None,
            notes: None,
        },
        &Placer::default(),
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    (placed.order_id, placed.attempt_id)
}

pub(super) async fn pay(runtime: &PgPool, tenant: Uuid, attempt: Uuid) {
    let mut tx = tenant_tx(runtime, tenant).await.unwrap();
    payments::apply_outcome(&mut tx, attempt, Outcome::Succeeded, ACTOR)
        .await
        .unwrap();
    tx.commit().await.unwrap();
}

async fn on_hand(runtime: &PgPool, tenant: Uuid, variant: Uuid) -> (i32, i32) {
    let mut tx = tenant_tx(runtime, tenant).await.unwrap();
    let l = inventory::get(&mut tx, variant).await.unwrap();
    (l.on_hand, l.reserved)
}

pub(super) async fn run<T>(
    runtime: &PgPool,
    tenant: Uuid,
    f: impl AsyncFnOnce(&mut TenantTx) -> Result<T, Error>,
) -> Result<T, Error> {
    let mut tx = tenant_tx(runtime, tenant).await.unwrap();
    let out = f(&mut tx).await?;
    tx.commit().await.unwrap();
    Ok(out)
}

async fn emails(runtime: &PgPool, tenant: Uuid, template: &str) -> Vec<(String, String)> {
    let mut tx = tenant_tx(runtime, tenant).await.unwrap();
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT coalesce(body_text, ''), attachments::text FROM email_messages
         WHERE template = $1 ORDER BY created_at",
    )
    .bind(template)
    .fetch_all(&mut *tx)
    .await
    .unwrap();
    rows
}

/// Label (personal pickup) → shipped → delivered.
pub(super) async fn ship_and_deliver(runtime: &PgPool, s: &Setup, order: Uuid) {
    let t = s.shop.tenant;
    fulfillment::create_label(
        runtime,
        &carriers(),
        &testkit::memory_storage(),
        t,
        ACTOR,
        order,
        &LabelInput::default(),
    )
    .await
    .unwrap();
    let urls = PublicUrls::default();
    run(runtime, t, async |tx| {
        fulfillment::ship(tx, &urls, ACTOR, order).await
    })
    .await
    .unwrap();
    run(runtime, t, async |tx| {
        fulfillment::deliver(tx, &urls, ACTOR, order).await
    })
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn prepaid_invoice_dispatch_and_partial_refund_with_credit_note(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "wp12-prepaid").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;

    // A17.1: nothing before the payment.
    assert_eq!(
        invoicing::issue(&runtime, &rates(), t, order, Utc::now())
            .await
            .unwrap(),
        Issued::NotDue
    );
    pay(&runtime, t, attempt).await;
    let Issued::New(invoice) = invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap()
    else {
        panic!("expected a new invoice");
    };
    assert_eq!(
        invoicing::issue(&runtime, &rates(), t, order, Utc::now())
            .await
            .unwrap(),
        Issued::Existing(invoice),
        "idempotent"
    );
    let (_, doc, _) = run(&runtime, t, async |tx| invoicing::get(tx, invoice).await)
        .await
        .unwrap();
    let year = invoicing::prague::date(Utc::now()).format("%Y").to_string();
    assert_eq!(doc.number, format!("FV{year}00001"));
    assert_eq!(doc.taxable_supply_date, invoicing::prague::date(Utc::now()));
    assert!(doc.payment.paid);
    let o = run(&runtime, t, async |tx| orders::view(tx, order).await)
        .await
        .unwrap();
    assert_eq!(
        doc.totals.gross_minor, o.total.amount_minor,
        "A15: never re-priced"
    );
    assert_eq!(doc.totals.vat_minor, o.vat_total.amount_minor);

    // Immutable: the runtime role cannot rewrite an issued document.
    let mut tx = tenant_tx(&runtime, t).await.unwrap();
    let denied = sqlx::query("UPDATE invoices SET document = '{}' WHERE id = $1")
        .bind(invoice)
        .execute(&mut *tx)
        .await;
    assert!(denied.is_err(), "invoices must be immutable");
    drop(tx);

    // Dispatch commits the reserved stock (A13).
    let before = on_hand(&runtime, t, s.shop.variants[0]).await;
    ship_and_deliver(&runtime, &s, order).await;
    let after = on_hand(&runtime, t, s.shop.variants[0]).await;
    assert_eq!((after.0, after.1), (before.0 - 2, before.1 - 2));
    for (template, said) in [
        ("order_shipped", "je připravená k vyzvednutí"),
        ("order_delivered", "byla předána"),
    ] {
        let sent = emails(&runtime, t, template).await;
        assert_eq!(sent.len(), 1);
        let text = &sent[0].0;
        assert!(text.contains(said), "{text}");
        for shipping in ["na cestě", "dopravci", "doručena"] {
            assert!(!text.contains(shipping), "{template} says {shipping}");
        }
    }
    let o = run(&runtime, t, async |tx| orders::view(tx, order).await)
        .await
        .unwrap();
    assert_eq!(o.status.as_str(), "delivered");

    // A15: one of two units now, the other later; together exactly the line's allocation.
    let line = o.lines[0].clone();
    let line_id = run(&runtime, t, async |tx| {
        Ok(sqlx::query_scalar::<_, Uuid>(
            "SELECT id FROM order_lines WHERE order_id = $1 ORDER BY position LIMIT 1",
        )
        .bind(order)
        .fetch_one(&mut **tx)
        .await?)
    })
    .await
    .unwrap();
    let urls = PublicUrls::default();
    let one = |q| RefundInput {
        lines: vec![RefundLine {
            order_line_id: line_id,
            quantity: q,
        }],
        iban: Some("CZ65 0800 0000 1920 0014 5399".into()),
        ..RefundInput::default()
    };
    let first = refunds::refund_order(
        &runtime,
        &settings().payments,
        &urls,
        t,
        ACTOR,
        order,
        None,
        &one(1),
    )
    .await
    .unwrap();
    assert!(first.credit_note_id.is_some());
    assert_eq!(first.plan.amount.amount_minor, line.total.amount_minor / 2);
    // Over-refunding is refused.
    let err = refunds::refund_order(
        &runtime,
        &settings().payments,
        &urls,
        t,
        ACTOR,
        order,
        None,
        &one(2),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            err,
            Error::Validation {
                code: "invalid_refund",
                ..
            }
        ),
        "{err:?}"
    );
    let second = refunds::refund_order(
        &runtime,
        &settings().payments,
        &urls,
        t,
        ACTOR,
        order,
        None,
        &one(1),
    )
    .await
    .unwrap();
    assert_eq!(
        first.plan.amount.amount_minor + second.plan.amount.amount_minor,
        line.total.amount_minor
    );
    let (_, cn, _) = run(&runtime, t, async |tx| {
        invoicing::get(tx, second.credit_note_id.unwrap()).await
    })
    .await
    .unwrap();
    assert_eq!(
        cn.number,
        format!("DB{year}00002"),
        "gapless credit note series"
    );
    assert_eq!(cn.original.as_ref().unwrap().id, invoice);
    assert_eq!(cn.totals.gross_minor, -second.plan.amount.amount_minor);
    let o = run(&runtime, t, async |tx| orders::view(tx, order).await)
        .await
        .unwrap();
    assert_eq!(o.payment.status.as_str(), "partially_refunded");
    assert_eq!(emails(&runtime, t, "order_refunded").await.len(), 2);
    // The dashboard nets refunds against the order's revenue (WP14 follow-up).
    let today = commerce::invoicing::prague::date(Utc::now());
    let d = run(&runtime, t, async |tx| {
        commerce::analytics::dashboard(
            tx,
            &commerce::analytics::DashboardQuery {
                from: today - chrono::Days::new(1),
                to: today + chrono::Days::new(1),
                market_id: None,
            },
        )
        .await
    })
    .await
    .unwrap();
    assert_eq!(
        d.sales[0].revenue_minor,
        o.total.amount_minor - line.total.amount_minor
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn cod_is_invoiced_on_dispatch_and_a_returned_parcel_is_restocked(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "wp12-cod").await;
    let t = s.shop.tenant;
    let start = on_hand(&runtime, t, s.shop.variants[0]).await;
    let (order, _) = place(&runtime, &s, MethodKind::Cod).await;
    assert_eq!(
        invoicing::issue(&runtime, &rates(), t, order, Utc::now())
            .await
            .unwrap(),
        Issued::NotDue,
        "A17.2: COD is invoiced on dispatch"
    );
    fulfillment::create_label(
        &runtime,
        &carriers(),
        &testkit::memory_storage(),
        t,
        ACTOR,
        order,
        &LabelInput::default(),
    )
    .await
    .unwrap();
    let urls = PublicUrls::default();
    run(&runtime, t, async |tx| {
        fulfillment::ship(tx, &urls, ACTOR, order).await
    })
    .await
    .unwrap();
    // The dispatch invoice must exist before a returned parcel can be corrected.
    let early = run(&runtime, t, async |tx| {
        fulfillment::returned_to_sender(tx, ACTOR, order, Utc::now()).await
    })
    .await;
    assert!(
        matches!(
            early,
            Err(Error::Conflict {
                code: "invoice_pending",
                ..
            })
        ),
        "{early:?}"
    );
    let Issued::New(invoice) = invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap()
    else {
        panic!("expected the dispatch invoice");
    };
    let (_, doc, _) = run(&runtime, t, async |tx| invoicing::get(tx, invoice).await)
        .await
        .unwrap();
    assert!(!doc.payment.paid);
    assert_eq!(doc.payment.method, "cod");

    run(&runtime, t, async |tx| {
        fulfillment::returned_to_sender(tx, ACTOR, order, Utc::now()).await
    })
    .await
    .unwrap();
    let back = on_hand(&runtime, t, s.shop.variants[0]).await;
    assert_eq!(back, start, "restocked and nothing reserved");
    let invoices = run(&runtime, t, async |tx| {
        invoicing::list_for_order(tx, order).await
    })
    .await
    .unwrap();
    assert_eq!(
        invoices.len(),
        2,
        "the unpaid invoice is cancelled by a credit note"
    );
    assert_eq!(
        invoices[1].total.amount_minor,
        -invoices[0].total.amount_minor
    );
    let o = run(&runtime, t, async |tx| orders::view(tx, order).await)
        .await
        .unwrap();
    assert_eq!(o.status.as_str(), "returned");
}

#[sqlx::test(migrations = "../../migrations")]
async fn cancelling_a_paid_order_releases_stock_refunds_and_issues_a_credit_note(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "wp12-cancel").await;
    let t = s.shop.tenant;
    let start = on_hand(&runtime, t, s.shop.variants[0]).await;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    let urls = PublicUrls::default();
    let input = CancelInput {
        reason: Some("out of stock".into()),
        iban: Some("CZ6508000000192000145399".into()),
    };
    // A17: the credit note needs the invoice, which the job has not issued yet.
    let err = refunds::cancel(
        &runtime,
        &settings().payments,
        &urls,
        t,
        ACTOR,
        order,
        &input,
    )
    .await
    .unwrap_err();
    assert!(
        matches!(
            err,
            Error::Conflict {
                code: "invoice_pending",
                ..
            }
        ),
        "{err:?}"
    );
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    let out = refunds::cancel(
        &runtime,
        &settings().payments,
        &urls,
        t,
        ACTOR,
        order,
        &input,
    )
    .await
    .unwrap();
    let refund = out.refund.unwrap();
    assert!(refund.plan.full);
    let o = run(&runtime, t, async |tx| orders::view(tx, order).await)
        .await
        .unwrap();
    assert_eq!(refund.plan.amount.amount_minor, o.total.amount_minor);
    assert_eq!(o.status.as_str(), "cancelled");
    assert_eq!(o.payment.status.as_str(), "refunded");
    assert_eq!(on_hand(&runtime, t, s.shop.variants[0]).await, start);
    assert_eq!(emails(&runtime, t, "order_cancelled").await.len(), 1);
}

#[sqlx::test(migrations = "../../migrations")]
async fn concurrent_withdrawal_requests_issue_only_three_emails(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 16).await;
    let s = setup(&runtime, "wp25-withdraw-quota").await;
    let tenant = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, tenant, attempt).await;
    ship_and_deliver(&runtime, &s, order).await;
    let number = run(&runtime, tenant, async |tx| {
        Ok(orders::view(tx, order).await?.number)
    })
    .await
    .unwrap();
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..12 {
        let pool = runtime.clone();
        let number = number.clone();
        let market = s.shop.cz;
        tasks.spawn(async move {
            run(&pool, tenant, async |tx| {
                let c = ctx(tx, market).await;
                withdrawals::request_link(
                    tx,
                    &c,
                    &LinkRequest {
                        order_number: number,
                        email: "jana@example.test".into(),
                    },
                )
                .await
            })
            .await
        });
    }
    while let Some(outcome) = tasks.join_next().await {
        outcome.unwrap().unwrap();
    }
    assert_eq!(emails(&runtime, tenant, "withdrawal_link").await.len(), 3);
}

#[sqlx::test(migrations = "../../migrations")]
async fn withdrawal_link_declaration_receipt_restock_and_refund(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "wp12-withdraw").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    let number = run(&runtime, t, async |tx| {
        Ok(orders::view(tx, order).await?.number)
    })
    .await
    .unwrap();
    let link = |email: &str| LinkRequest {
        order_number: number.clone(),
        email: email.into(),
    };
    // Not dispatched yet: no link (but the same neutral answer).
    run(&runtime, t, async |tx| {
        let c = ctx(tx, s.shop.cz).await;
        withdrawals::request_link(tx, &c, &link("jana@example.test")).await
    })
    .await
    .unwrap();
    assert!(emails(&runtime, t, "withdrawal_link").await.is_empty());
    ship_and_deliver(&runtime, &s, order).await;
    // A wrong email gets the same answer and no link.
    run(&runtime, t, async |tx| {
        let c = ctx(tx, s.shop.cz).await;
        withdrawals::request_link(tx, &c, &link("someone@example.test")).await
    })
    .await
    .unwrap();
    assert!(emails(&runtime, t, "withdrawal_link").await.is_empty());
    run(&runtime, t, async |tx| {
        let c = ctx(tx, s.shop.cz).await;
        withdrawals::request_link(tx, &c, &link(" Jana@Example.test ")).await
    })
    .await
    .unwrap();
    let mail = emails(&runtime, t, "withdrawal_link").await;
    assert_eq!(mail.len(), 1);
    let token = mail[0]
        .0
        .split("/withdraw?t=")
        .nth(1)
        .unwrap()
        .chars()
        .take(64)
        .collect::<String>();

    let form = run(&runtime, t, async |tx| {
        let o = withdrawals::order_by_token(tx, &token).await?;
        withdrawals::form(tx, o).await
    })
    .await
    .unwrap();
    assert!(form.eligible && form.needs_iban);
    assert!(form.deadline.is_some());
    let all: Vec<RefundLine> = form
        .lines
        .iter()
        .map(|l| RefundLine {
            order_line_id: l.order_line_id,
            quantity: l.withdrawable,
        })
        .collect();
    let declare = |confirm: bool, iban: Option<&str>| DeclareInput {
        lines: all.clone(),
        iban: iban.map(str::to_owned),
        note: None,
        confirm,
    };
    // A19: the explicit confirmation step, and the bank account for a transfer refund.
    for (input, code) in [
        (
            declare(false, Some("CZ6508000000192000145399")),
            "confirmation_required",
        ),
        (declare(true, None), "iban_required"),
    ] {
        let err = run(&runtime, t, async |tx| {
            let c = ctx(tx, s.shop.cz).await;
            let o = withdrawals::consume_token(tx, &token).await?;
            withdrawals::declare(tx, &c, o, &input, "web").await
        })
        .await
        .unwrap_err();
        assert!(
            matches!(err, Error::Validation { code: c, .. } if c == code),
            "{err:?}"
        );
    }
    let receipt = run(&runtime, t, async |tx| {
        let c = ctx(tx, s.shop.cz).await;
        let o = withdrawals::consume_token(tx, &token).await?;
        withdrawals::declare(
            tx,
            &c,
            o,
            &declare(true, Some("CZ6508000000192000145399")),
            "web",
        )
        .await
    })
    .await
    .unwrap();
    assert!(receipt.declaration.contains(&number));
    let due = invoicing::prague::local(receipt.refund_due_at);
    assert_eq!(
        due.date(),
        invoicing::prague::date(receipt.declared_at) + chrono::Days::new(14)
    );
    assert_eq!(due.time().to_string(), "23:59:59.999", "the whole last day");
    let r = emails(&runtime, t, "withdrawal_receipt").await;
    assert_eq!(r.len(), 1);
    assert!(
        r[0].0.contains(&number),
        "the receipt carries the declaration"
    );
    // Single use.
    let reused = run(&runtime, t, async |tx| {
        withdrawals::consume_token(tx, &token).await
    })
    .await;
    assert!(matches!(reused, Err(Error::NotFound)));

    let w = run(&runtime, t, async |tx| {
        Ok(withdrawals::list(tx, &Default::default(), None, None)
            .await?
            .items)
    })
    .await
    .unwrap()
    .remove(0);
    assert_eq!(w.customer_name.as_deref(), Some("Jana Nováková"));
    let to_refund = w.amount.clone();
    let urls = PublicUrls::default();
    let early = withdrawals::refund(&runtime, &settings().payments, &urls, t, ACTOR, w.id).await;
    assert!(matches!(
        early,
        Err(Error::Conflict {
            code: "goods_not_back",
            ..
        })
    ));
    let stock = on_hand(&runtime, t, s.shop.variants[0]).await;
    run(&runtime, t, async |tx| {
        withdrawals::receive(tx, ACTOR, w.id).await
    })
    .await
    .unwrap();
    assert_eq!(
        on_hand(&runtime, t, s.shop.variants[0]).await.0,
        stock.0 + 2,
        "restocked"
    );
    let out = withdrawals::refund(&runtime, &settings().payments, &urls, t, ACTOR, w.id)
        .await
        .unwrap();
    // Everything was withdrawn: the outbound shipping and the COD-free payment go back too.
    assert!(out.plan.full);
    assert!(out.plan.lines.iter().any(|l| l.kind == "shipping"));
    assert_eq!(to_refund, Some(out.plan.amount.clone()), "as listed before");
    let o = run(&runtime, t, async |tx| orders::view(tx, order).await)
        .await
        .unwrap();
    assert_eq!(o.status.as_str(), "returned");
    assert_eq!(o.payment.status.as_str(), "refunded");
    let w = run(&runtime, t, async |tx| withdrawals::get(tx, w.id).await)
        .await
        .unwrap();
    assert_eq!(w.status, "refunded");
    assert_eq!(w.amount, to_refund, "what was returned");
    // Refunded once: a repeated (or concurrent) request is refused.
    let again = withdrawals::refund(&runtime, &settings().payments, &urls, t, ACTOR, w.id).await;
    assert!(
        matches!(
            again,
            Err(Error::Conflict {
                code: "already_refunded",
                ..
            })
        ),
        "{again:?}"
    );

    assert_eq!(w.iban.as_deref(), Some("CZ6508000000192000145399"));
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_withdrawal_period_is_the_whole_14th_day_after_the_delivery_day(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "withdraw-days").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    ship_and_deliver(&runtime, &s, order).await;
    let form = async |delivered: DateTime<Utc>| {
        run(&runtime, t, async |tx| {
            sqlx::query("UPDATE shipments SET delivered_at = $2 WHERE order_id = $1")
                .bind(order)
                .bind(delivered)
                .execute(&mut **tx)
                .await?;
            withdrawals::form(tx, order).await
        })
        .await
        .unwrap()
    };
    for (delivered, deadline, case) in [
        (
            "2026-12-27T22:30:00Z",
            "2027-01-10T22:59:59.999Z",
            "winter 23:30",
        ),
        (
            "2026-12-27T23:30:00Z",
            "2027-01-11T22:59:59.999Z",
            "winter 00:30",
        ),
        (
            "2026-07-01T21:30:00Z",
            "2026-07-15T21:59:59.999Z",
            "summer 23:30",
        ),
        (
            "2026-07-01T22:30:00Z",
            "2026-07-16T21:59:59.999Z",
            "summer 00:30",
        ),
        (
            "2026-03-28T23:30:00Z",
            "2026-04-12T21:59:59.999Z",
            "29 March 00:30",
        ),
        (
            "2026-03-29T21:30:00Z",
            "2026-04-12T21:59:59.999Z",
            "29 March 23:30",
        ),
        (
            "2026-03-15T11:00:00Z",
            "2026-03-29T21:59:59.999Z",
            "ends 29 March",
        ),
        (
            "2026-10-24T22:30:00Z",
            "2026-11-08T22:59:59.999Z",
            "25 October 00:30",
        ),
        (
            "2026-10-25T22:30:00Z",
            "2026-11-08T22:59:59.999Z",
            "25 October 23:30",
        ),
        (
            "2026-10-11T10:00:00Z",
            "2026-10-25T22:59:59.999Z",
            "ends 25 October",
        ),
    ] {
        let deadline: DateTime<Utc> = deadline.parse().unwrap();
        assert_eq!(
            form(delivered.parse().unwrap()).await.deadline,
            Some(deadline),
            "{case}"
        );
    }
    let ago = |days| Utc::now() - chrono::Duration::days(days);
    assert!(!form(ago(14)).await.past_deadline, "the last day");
    assert!(form(ago(15)).await.past_deadline, "the day after");

    let offers = async |days: Option<i16>| {
        run(&runtime, t, async |tx| {
            sqlx::query("UPDATE markets SET returns_days = $2 WHERE id = $1")
                .bind(s.shop.cz)
                .bind(days)
                .execute(&mut **tx)
                .await?;
            Ok(())
        })
        .await
        .unwrap();
    };
    let offered = async |delivered| json!(form(delivered).await)["offered_days"].clone();
    assert_eq!(offered(ago(20)).await, json!(null), "nothing offered");
    offers(Some(14)).await;
    assert_eq!(offered(ago(15)).await, json!(null), "not more than the law");
    offers(Some(60)).await;
    assert_eq!(offered(ago(14)).await, json!(null), "the law still holds");
    assert_eq!(offered(ago(15)).await, json!(60));
    assert_eq!(offered(ago(60)).await, json!(60), "the last day offered");
    assert_eq!(offered(ago(61)).await, json!(null), "the day after it");
    assert!(form(ago(20)).await.past_deadline, "the period of the law");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_withdrawal_is_late_only_when_no_weekend_or_holiday_can_have_moved_the_end(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let shop = testkit::storefront::shop(&runtime, "withdraw-late").await;
    let order =
        testkit::storefront::raw_order(&runtime, &shop, shop.cz, "CZK", 12_900, 1, "delivered")
            .await;
    for (declared, late, case) in [
        (
            "2025-12-24T22:30:00Z",
            false,
            "Wednesday 24 December 23:30, the 14th day and a holiday",
        ),
        (
            "2025-12-24T23:30:00Z",
            false,
            "Thursday 25 December 00:30, a holiday",
        ),
        (
            "2025-12-29T22:30:00Z",
            false,
            "Monday 29 December 23:30, the next working day",
        ),
        ("2025-12-29T23:30:00Z", true, "Tuesday 30 December 00:30"),
    ] {
        let id = Uuid::now_v7();
        let w = run(&runtime, shop.tenant, async |tx| {
            sqlx::query(
                "INSERT INTO withdrawals (id, tenant_id, order_id, email, locale, channel, declaration,
                                          delivered_at, declared_at, refund_due_at)
                 VALUES ($1, $2, $3, 'jana@example.test', 'cs', 'web', 'x',
                         '2025-12-10T11:00:00Z', $4, now())",
            )
            .bind(id)
            .bind(shop.tenant)
            .bind(order)
            .bind(declared.parse::<DateTime<Utc>>().unwrap())
            .execute(&mut **tx)
            .await?;
            withdrawals::get(tx, id).await
        })
        .await
        .unwrap();
        assert_eq!(w.late, late, "{case}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_placed_order_keeps_its_vat_rate_when_a_new_one_starts(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "vat-kept").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    sqlx::query(
        "INSERT INTO platform.tax_categories (country, code, rate, valid_from)
         VALUES ('CZ', 'standard', 25, '2025-08-01')",
    )
    .execute(&db)
    .await
    .unwrap();
    pay(&runtime, t, attempt).await;
    let Issued::New(invoice) = invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap()
    else {
        panic!("expected a new invoice");
    };
    let (_, doc, _) = run(&runtime, t, async |tx| invoicing::get(tx, invoice).await)
        .await
        .unwrap();
    assert!(
        doc.lines
            .iter()
            .all(|l| l.vat_rate == Some(commerce::tax::TaxRate(2100)))
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn wp12_tables_are_isolated_per_tenant(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let a = setup(&runtime, "wp12-iso-a").await;
    let b = setup(&runtime, "wp12-iso-b").await;
    let (order, attempt) = place(&runtime, &a, MethodKind::BankTransfer).await;
    pay(&runtime, a.shop.tenant, attempt).await;
    invoicing::issue(&runtime, &rates(), a.shop.tenant, order, Utc::now())
        .await
        .unwrap();
    ship_and_deliver(&runtime, &a, order).await;
    run(&runtime, a.shop.tenant, async |tx| {
        let c = ctx(tx, a.shop.cz).await;
        let number = orders::view(tx, order).await?.number;
        withdrawals::request_link(
            tx,
            &c,
            &LinkRequest {
                order_number: number,
                email: "jana@example.test".into(),
            },
        )
        .await
    })
    .await
    .unwrap();
    let mut tx = tenant_tx(&runtime, b.shop.tenant).await.unwrap();
    for table in [
        "shipments",
        "invoices",
        "invoice_series",
        "withdrawal_tokens",
        "carrier_accounts",
        "documents",
    ] {
        let n: i64 =
            sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        assert_eq!(n, 0, "{table} leaks across tenants");
    }
    // Writing into another tenant's rows is refused by the policy.
    let forged = sqlx::query(
        "INSERT INTO shipments (tenant_id, order_id, carrier, status, created_by)
         VALUES ($1, $2, 'ppl', 'creating', 'x')",
    )
    .bind(a.shop.tenant)
    .bind(order)
    .execute(&mut *tx)
    .await;
    assert!(forged.is_err());
    drop(tx);
    // The withdrawal link of tenant A does not open in tenant B.
    let mut tx = tenant_tx(&runtime, a.shop.tenant).await.unwrap();
    let body: String = sqlx::query_scalar(
        "SELECT body_text FROM email_messages WHERE template = 'withdrawal_link'",
    )
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    drop(tx);
    let token: String = body
        .split("/withdraw?t=")
        .nth(1)
        .unwrap()
        .chars()
        .take(64)
        .collect();
    let other = run(&runtime, b.shop.tenant, async |tx| {
        withdrawals::order_by_token(tx, &token).await
    })
    .await;
    assert!(matches!(other, Err(Error::NotFound)));
    // Nor its shipments.
    let s = run(&runtime, b.shop.tenant, async |tx| {
        fulfillment::shipments(tx, order).await
    })
    .await
    .unwrap();
    assert!(s.is_empty());
    let own = run(&runtime, a.shop.tenant, async |tx| {
        fulfillment::shipments(tx, order).await
    })
    .await
    .unwrap();
    assert_eq!(own[0].status, ShipmentStatus::Delivered);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_returned_parcel_after_a_withdrawal_restocks_only_what_is_not_back(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "wp12-restock").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    ship_and_deliver(&runtime, &s, order).await;
    let (v0, v1) = (s.shop.variants[0], s.shop.variants[1]);
    let (a0, a1) = (
        on_hand(&runtime, t, v0).await.0,
        on_hand(&runtime, t, v1).await.0,
    );
    // The second line (1 × variant 1) is withdrawn and comes back.
    let w = run(&runtime, t, async |tx| {
        let c = ctx(tx, s.shop.cz).await;
        let f = withdrawals::form(tx, order).await?;
        let line = f.lines[1].order_line_id;
        withdrawals::declare(
            tx,
            &c,
            order,
            &DeclareInput {
                lines: vec![RefundLine {
                    order_line_id: line,
                    quantity: 1,
                }],
                iban: Some("CZ6508000000192000145399".into()),
                note: None,
                confirm: true,
            },
            "account",
        )
        .await
    })
    .await
    .unwrap();
    run(&runtime, t, async |tx| {
        withdrawals::receive(tx, ACTOR, w.id).await
    })
    .await
    .unwrap();
    assert_eq!(on_hand(&runtime, t, v1).await.0, a1 + 1);
    // Then the (whole) parcel is reported back: only what is not back yet is restocked.
    run(&runtime, t, async |tx| {
        fulfillment::returned_to_sender(tx, ACTOR, order, Utc::now()).await
    })
    .await
    .unwrap();
    assert_eq!(on_hand(&runtime, t, v0).await.0, a0 + 2);
    assert_eq!(on_hand(&runtime, t, v1).await.0, a1 + 1, "never twice");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_return_waits_for_the_merchant_once_the_goods_or_a_proof_are_here(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "return-turn").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    ship_and_deliver(&runtime, &s, order).await;
    let declare = async |line: usize| {
        run(&runtime, t, async |tx| {
            let c = ctx(tx, s.shop.cz).await;
            let form = withdrawals::form(tx, order).await?;
            let input = DeclareInput {
                lines: vec![RefundLine {
                    order_line_id: form.lines[line].order_line_id,
                    quantity: 1,
                }],
                iban: Some("CZ6508000000192000145399".into()),
                note: None,
                confirm: true,
            };
            withdrawals::declare(tx, &c, order, &input, "account").await
        })
        .await
        .unwrap()
        .id
    };
    let waits = async |id: Uuid| {
        run(&runtime, t, async |tx| {
            let withdrawal = serde_json::to_value(withdrawals::get(tx, id).await?).unwrap();
            let filter = orders::OrderFilter::default();
            let (listed, _) = orders::admin_list(tx, &filter, None, 50).await?;
            let row = listed.into_iter().find(|o| o.order.id == order).unwrap();
            let row = serde_json::to_value(row).unwrap();
            Ok((
                withdrawal["to_refund"].clone(),
                row["return_to_refund"].clone(),
                row["return_awaited"].clone(),
            ))
        })
        .await
        .unwrap()
    };

    let proven = declare(0).await;
    assert_eq!(
        waits(proven).await,
        (false.into(), false.into(), true.into())
    );
    run(&runtime, t, async |tx| {
        withdrawals::record_proof(tx, ACTOR, proven).await
    })
    .await
    .unwrap();
    assert_eq!(waits(proven).await, (true.into(), true.into(), true.into()));
    let refund = async |id: Uuid| {
        let urls = PublicUrls::default();
        withdrawals::refund(&runtime, &settings().payments, &urls, t, ACTOR, id)
            .await
            .unwrap();
    };
    refund(proven).await;
    assert_eq!(
        waits(proven).await,
        (false.into(), false.into(), true.into()),
        "refunded on a proof, the goods are still on their way"
    );
    run(&runtime, t, async |tx| {
        withdrawals::receive(tx, ACTOR, proven).await
    })
    .await
    .unwrap();
    assert_eq!(
        waits(proven).await,
        (false.into(), false.into(), false.into())
    );

    let received = declare(1).await;
    assert_eq!(
        waits(received).await,
        (false.into(), false.into(), true.into())
    );
    run(&runtime, t, async |tx| {
        withdrawals::receive(tx, ACTOR, received).await
    })
    .await
    .unwrap();
    assert_eq!(
        waits(received).await,
        (true.into(), true.into(), false.into())
    );

    refund(received).await;
    assert_eq!(
        waits(received).await,
        (false.into(), false.into(), false.into())
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn the_withdrawal_list_names_the_amount_each_refund_will_return(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "withdrawal-amounts").await;
    let t = s.shop.tenant;
    let list = async || {
        run(&runtime, t, async |tx| {
            Ok(withdrawals::list(tx, &Default::default(), None, None)
                .await?
                .items)
        })
        .await
        .unwrap()
    };
    let declare = async |order: Uuid, line: usize, quantity: i32| {
        run(&runtime, t, async |tx| {
            let c = ctx(tx, s.shop.cz).await;
            let f = withdrawals::form(tx, order).await?;
            let input = DeclareInput {
                lines: vec![RefundLine {
                    order_line_id: f.lines[line].order_line_id,
                    quantity,
                }],
                iban: Some("CZ6508000000192000145399".into()),
                note: None,
                confirm: true,
            };
            withdrawals::declare(tx, &c, order, &input, "account").await
        })
        .await
        .unwrap()
        .id
    };
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    ship_and_deliver(&runtime, &s, order).await;

    let urls = PublicUrls::default();
    let mut returned = 0;
    for (line, quantity) in [(0, 1), (0, 1), (1, 1)] {
        let id = declare(order, line, quantity).await;
        let listed = list().await;
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].lines[0].quantity, quantity);
        assert!(!listed[0].lines[0].options_label.is_empty());
        run(&runtime, t, async |tx| {
            withdrawals::receive(tx, ACTOR, id).await
        })
        .await
        .unwrap();
        let out = withdrawals::refund(&runtime, &settings().payments, &urls, t, ACTOR, id)
            .await
            .unwrap();
        assert_eq!(listed[0].amount, Some(out.plan.amount.clone()));
        returned += out.plan.amount.amount_minor;
    }
    let total = run(&runtime, t, async |tx| {
        Ok(orders::view(tx, order).await?.total)
    })
    .await
    .unwrap();
    assert_eq!(returned, total.amount_minor);

    let refund_state = async || {
        let w = list().await.remove(0);
        let state = serde_json::to_value(&w).unwrap()["refund"].clone();
        (state, w.amount.is_some())
    };
    let (unpaid, _) = place(&runtime, &s, MethodKind::Cod).await;
    ship_and_deliver(&runtime, &s, unpaid).await;
    let id = declare(unpaid, 0, 1).await;
    assert_eq!(refund_state().await, ("not_paid".into(), false));
    run(&runtime, t, async |tx| {
        sqlx::query("UPDATE withdrawals SET status = 'refunded' WHERE id = $1")
            .bind(id)
            .execute(&mut **tx)
            .await?;
        Ok(())
    })
    .await
    .unwrap();

    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    ship_and_deliver(&runtime, &s, order).await;
    let id = declare(order, 0, 2).await;
    assert_eq!(refund_state().await, ("due".into(), true));
    let taken = async || {
        serde_json::to_value(list().await.remove(0)).unwrap()["refunded_elsewhere"].clone()
    };
    assert_eq!(taken().await, 0);
    let line = list().await[0].lines[0].order_line_id;
    let by_hand = RefundInput {
        lines: vec![RefundLine {
            order_line_id: line,
            quantity: 1,
        }],
        iban: Some("CZ6508000000192000145399".into()),
        ..RefundInput::default()
    };
    refunds::refund_order(
        &runtime,
        &settings().payments,
        &urls,
        t,
        ACTOR,
        order,
        None,
        &by_hand,
    )
    .await
    .unwrap();
    run(&runtime, t, async |tx| {
        withdrawals::receive(tx, ACTOR, id).await
    })
    .await
    .unwrap();
    let refused = withdrawals::refund(&runtime, &settings().payments, &urls, t, ACTOR, id).await;
    assert!(
        matches!(
            &refused,
            Err(Error::Validation {
                code: "invalid_refund",
                ..
            })
        ),
        "{refused:?}"
    );
    let set_refund = async |status: &'static str| {
        run(&runtime, t, async |tx| {
            sqlx::query("UPDATE refunds SET status = $2 WHERE order_id = $1")
                .bind(order)
                .bind(status)
                .execute(&mut **tx)
                .await?;
            Ok(serde_json::to_value(
                withdrawals::list(tx, &Default::default(), None, None)
                    .await?
                    .items
                    .remove(0),
            )
            .unwrap())
        })
        .await
        .unwrap()
    };
    let pending = set_refund("pending").await;
    assert_eq!(pending["refunded_elsewhere"], 1, "the limit counts it");
    assert_eq!(pending["refund_on_its_way"], 1, "nobody confirmed it");
    let failed = set_refund("failed").await;
    assert_eq!(failed["refunded_elsewhere"], 1, "the limit counts it");
    assert_eq!(failed["refund_failed"], 1);
    assert_eq!(failed["refund_on_its_way"], 0);
    let by_hand_minor: i64 = run(&runtime, t, async |tx| {
        Ok(
            sqlx::query_scalar("SELECT amount_minor FROM refunds WHERE order_id = $1")
                .bind(order)
                .fetch_one(&mut **tx)
                .await?,
        )
    })
    .await
    .unwrap();
    assert_eq!(failed["failed_amount"]["amount_minor"], by_hand_minor);
    assert_eq!(pending["failed_amount"], serde_json::Value::Null);
    let root: Uuid = run(&runtime, t, async |tx| {
        Ok(
            sqlx::query_scalar("SELECT id FROM refunds WHERE order_id = $1")
                .bind(order)
                .fetch_one(&mut **tx)
                .await?,
        )
    })
    .await
    .unwrap();
    refunds::retry(&runtime, &settings().payments, &urls, t, ACTOR, root)
        .await
        .unwrap();
    let counts = async |retry: &'static str| {
        run(&runtime, t, async |tx| {
            sqlx::query("UPDATE refunds SET status = $2 WHERE retry_of = $1")
                .bind(root)
                .bind(retry)
                .execute(&mut **tx)
                .await?;
            let w = serde_json::to_value(
                withdrawals::list(tx, &Default::default(), None, None)
                    .await?
                    .items
                    .remove(0),
            )
            .unwrap();
            assert_eq!(
                w["failed_amount"]["amount_minor"].as_i64(),
                (retry == "failed").then_some(by_hand_minor),
                "{retry}"
            );
            Ok(["refunded_elsewhere", "refund_on_its_way", "refund_failed"].map(|k| w[k].clone()))
        })
        .await
        .unwrap()
    };
    assert_eq!(counts("pending").await, [1, 1, 0], "tried again");
    assert_eq!(counts("failed").await, [1, 0, 1], "failed again");
    assert_eq!(counts("succeeded").await, [1, 0, 0], "returned");
    let partly = set_refund("succeeded").await;
    assert_eq!(refund_state().await, ("already_refunded".into(), true));
    assert_eq!(taken().await, 1, "one of the two pieces");
    assert_eq!(partly["refund_on_its_way"], 0);
    let rest: RefundInput = serde_json::from_value(partly["rest"].clone()).unwrap();
    assert_eq!(
        (rest.lines[0].order_line_id, rest.lines[0].quantity),
        (line, 1)
    );
    let plan = run(&runtime, t, async |tx| {
        refunds::plan(tx, order, &rest).await
    })
    .await
    .unwrap();
    assert_eq!(
        partly["amount"]["amount_minor"], plan.amount.amount_minor,
        "refunding the rest returns the amount the list names"
    );
    run(&runtime, t, async |tx| {
        sqlx::query("UPDATE orders SET payment_status = 'refunded' WHERE id = $1")
            .bind(order)
            .execute(&mut **tx)
            .await?;
        Ok(())
    })
    .await
    .unwrap();
    assert_eq!(taken().await, 1, "no refund covers the other piece");
    assert_eq!(refund_state().await, ("nothing_left".into(), false));
}

/// Places a bank-transfer order, imports a transfer for each of `amounts` (given the order's
/// total) and accepts their differences. Returns the order and its total.
async fn paid_by_transfers<const N: usize>(
    runtime: &PgPool,
    s: &Setup,
    expired: bool,
    amounts: impl FnOnce(i64) -> [i64; N],
) -> (Uuid, i64) {
    let t = s.shop.tenant;
    let (order, _) = place(runtime, s, MethodKind::BankTransfer).await;
    let total = run(runtime, t, async |tx| {
        let placed = orders::view(tx, order).await?;
        let total = placed.total.amount_minor;
        if expired {
            sqlx::query(
                "UPDATE orders SET payment_expires_at = now() - interval '1 minute' WHERE id = $1",
            )
            .bind(order)
            .execute(&mut **tx)
            .await?;
        }
        let account = bank::account(tx, s.shop.cz).await?.unwrap().id;
        let lines = amounts(total)
            .iter()
            .enumerate()
            .map(|(i, amount)| StatementLine {
                bank_tx_id: format!("{}-{i}", placed.number),
                booked_on: Utc::now().date_naive(),
                amount_minor: *amount,
                currency: "CZK".into(),
                variable_symbol: Some(placed.number.clone()),
                counterparty: None,
                counterparty_name: None,
                message: None,
                raw: json!({}),
            })
            .collect();
        let statement = Statement {
            iban: None,
            domestic: None,
            lines,
        };
        bank::import(tx, ACTOR, account, "camt053", &statement).await?;
        let open = bank::TxFilter {
            status: bank::TxStatus::OPEN.to_vec(),
            ..Default::default()
        };
        let waiting = bank::transactions(tx, &open, None, Some(10)).await?.items;
        assert_eq!(waiting.len(), N);
        for transfer in waiting {
            let accept = ResolveInput {
                action: ResolveAction::Accept,
                order_number: None,
                note: None,
            };
            bank::resolve(tx, ACTOR, transfer.id, &accept).await?;
        }
        Ok(total)
    })
    .await
    .unwrap();
    invoicing::issue(runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    (order, total)
}

async fn refund(
    runtime: &PgPool,
    tenant: Uuid,
    order: Uuid,
    input: RefundInput,
) -> Result<RefundOutcome, Error> {
    let input = RefundInput {
        iban: Some("CZ6508000000192000145399".into()),
        ..input
    };
    let payments = settings().payments;
    let urls = PublicUrls::default();
    refunds::refund_order(
        runtime, &payments, &urls, tenant, ACTOR, order, None, &input,
    )
    .await
}

pub(super) async fn refund_all(
    runtime: &PgPool,
    tenant: Uuid,
    order: Uuid,
) -> Result<RefundOutcome, Error> {
    let all = run(runtime, tenant, async |tx| {
        refunds::full_input(tx, order).await
    });
    refund(runtime, tenant, order, all.await?).await
}

async fn admin_order(runtime: &PgPool, tenant: Uuid, order: Uuid) -> Value {
    let detail = run(runtime, tenant, async |tx| {
        orders::admin_detail(tx, order).await
    });
    serde_json::to_value(detail.await.unwrap()).unwrap()
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_full_refund_of_a_short_transfer_returns_what_came_in(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "short-refund").await;
    let t = s.shop.tenant;
    let (order, total) = paid_by_transfers(&runtime, &s, false, |total| [total - 2_000]).await;
    let came = total - 2_000;

    let out = refund_all(&runtime, t, order).await.unwrap();
    assert_eq!(out.refund.amount_minor, came);
    assert!(out.plan.full, "nothing of the payment is left");
    let plan = serde_json::to_value(&out.plan).unwrap();
    assert_eq!(plan["amount"]["amount_minor"], came);
    assert_eq!(
        plan["limited_from"]["amount_minor"], total,
        "names what the chosen items cost"
    );
    let (_, credit_note, _) = run(&runtime, t, async |tx| {
        invoicing::get(tx, out.credit_note_id.unwrap()).await
    })
    .await
    .unwrap();
    assert_eq!(
        credit_note.totals.gross_minor.abs(),
        total,
        "all of the order is reversed, so the whole invoice is corrected"
    );
    let detail = admin_order(&runtime, t, order).await;
    assert_eq!(detail["order"]["payment"]["status"], "refunded");
    assert_eq!(detail["attempts"][0]["amount_minor"], total);
    assert_eq!(
        detail["transfers"][0]["amount_minor"], came,
        "the difference that was written off stays visible"
    );
    let again = refund_all(&runtime, t, order).await;
    assert!(again.is_err(), "{again:?}");
    let today = commerce::invoicing::prague::date(Utc::now());
    let query = DashboardQuery {
        from: today,
        to: today,
        market_id: None,
    };
    let sales = run(&runtime, t, async |tx| {
        analytics::dashboard(tx, &query).await
    })
    .await
    .unwrap()
    .sales;
    assert_eq!(sales[0].revenue_minor, 0, "a refunded order earned nothing");

    let (order, _) = paid_by_transfers(&runtime, &s, false, |total| [total - 2_000]).await;
    let cancelled = refunds::cancel(
        &runtime,
        &settings().payments,
        &PublicUrls::default(),
        t,
        ACTOR,
        order,
        &CancelInput::default(),
    )
    .await
    .unwrap();
    assert_eq!(cancelled.refund.unwrap().refund.amount_minor, came);
}

#[sqlx::test(migrations = "../../migrations")]
async fn earlier_refunds_lower_what_a_short_transfer_can_return(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "short-partly").await;
    let t = s.shop.tenant;
    let (order, total) = paid_by_transfers(&runtime, &s, false, |total| [total - 2_000]).await;
    let shipping = RefundInput {
        shipping: true,
        ..RefundInput::default()
    };
    let first = refund(&runtime, t, order, shipping).await.unwrap();
    assert_eq!(first.refund.amount_minor, 5_000, "less than what is left");
    assert_eq!(
        admin_order(&runtime, t, order).await["order"]["payment"]["status"],
        "partially_refunded"
    );
    let second = refund_all(&runtime, t, order).await.unwrap();
    assert_eq!(second.refund.amount_minor, total - 2_000 - 5_000);
    assert_eq!(
        admin_order(&runtime, t, order).await["order"]["payment"]["status"],
        "refunded"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_refund_counts_both_transfers_of_an_order(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "two-short").await;
    let (order, total) =
        paid_by_transfers(&runtime, &s, false, |total| [8_000, total - 10_000]).await;
    let out = refund_all(&runtime, s.shop.tenant, order).await.unwrap();
    assert_eq!(out.refund.amount_minor, total - 2_000);
}

#[sqlx::test(migrations = "../../migrations")]
async fn transfers_that_cover_the_order_are_refunded_with_its_total(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "covered").await;
    let t = s.shop.tenant;
    let (two, total) = paid_by_transfers(&runtime, &s, false, |total| [8_000, total - 8_000]).await;
    let (over, _) = paid_by_transfers(&runtime, &s, false, |total| [total + 2_000]).await;
    for order in [two, over] {
        let out = refund_all(&runtime, t, order).await.unwrap();
        assert_eq!(out.refund.amount_minor, total);
        let plan = serde_json::to_value(&out.plan).unwrap();
        assert_eq!(plan["limited_from"], Value::Null);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn returning_a_late_transfer_never_exceeds_what_came_in(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "late-refund").await;
    let t = s.shop.tenant;
    for (label, difference) in [("too much", 2_000), ("short", -2_000)] {
        let (order, total) =
            paid_by_transfers(&runtime, &s, true, |total| [total + difference]).await;
        let money = admin_order(&runtime, t, order).await["exception_money"].clone();
        assert_eq!(money["to_return"]["amount_minor"], total + difference);
        let by_hand = money["by_hand"].clone();
        let refunds = refunds::refund_exception(
            &runtime,
            &settings().payments,
            &PublicUrls::default(),
            t,
            ACTOR,
            order,
        )
        .await
        .unwrap();
        let returned: Vec<i64> = refunds.iter().map(|r| r.amount_minor).collect();
        assert_eq!(returned, [total + difference.min(0)], "{label}");
        assert_eq!(by_hand, true, "{label}: another amount than the order's");
        let detail = admin_order(&runtime, t, order).await;
        assert_eq!(detail["exception_money"], Value::Null, "{label}: settled");
        assert_eq!(detail["order"]["payment"]["status"], "refunded", "{label}");
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_withdrawal_from_a_short_paid_order_returns_what_came_in(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "withdrawal-short").await;
    let t = s.shop.tenant;
    let (order, total) = paid_by_transfers(&runtime, &s, false, |total| [total - 2_000]).await;
    ship_and_deliver(&runtime, &s, order).await;
    let withdrawal = run(&runtime, t, async |tx| {
        let c = ctx(tx, s.shop.cz).await;
        let input = DeclareInput {
            lines: refunds::full_input(tx, order).await?.lines,
            iban: Some("CZ6508000000192000145399".into()),
            note: None,
            confirm: true,
        };
        let id = withdrawals::declare(tx, &c, order, &input, "account")
            .await?
            .id;
        withdrawals::receive(tx, ACTOR, id).await
    })
    .await
    .unwrap();
    let urls = PublicUrls::default();
    let payments = settings().payments;
    let out = withdrawals::refund(&runtime, &payments, &urls, t, ACTOR, withdrawal.id)
        .await
        .unwrap();
    assert_eq!(out.refund.amount_minor, total - 2_000);
    assert_eq!(withdrawal.amount.unwrap().amount_minor, total - 2_000);
}

/// Refunds every unit of the order's first line, which costs more than the 100 Kč that came in.
async fn use_up_the_money(runtime: &PgPool, tenant: Uuid, order: Uuid) {
    let all = run(runtime, tenant, async |tx| {
        refunds::full_input(tx, order).await
    });
    let first_line = RefundInput {
        lines: all.await.unwrap().lines[..1].to_vec(),
        ..RefundInput::default()
    };
    let out = refund(runtime, tenant, order, first_line).await.unwrap();
    assert_eq!(out.refund.amount_minor, 10_000);
    assert_eq!(
        admin_order(runtime, tenant, order).await["order"]["payment"]["status"],
        "refunded"
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn cancelling_credits_the_whole_invoice_when_no_money_is_left(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "cancel-credits").await;
    let t = s.shop.tenant;
    let (some, total) = paid_by_transfers(&runtime, &s, false, |_| [10_000]).await;
    use_up_the_money(&runtime, t, some).await;
    let (all, _) = paid_by_transfers(&runtime, &s, false, |_| [10_000]).await;
    refund_all(&runtime, t, all).await.unwrap();
    for (order, notes) in [(some, 2), (all, 1)] {
        let out = refunds::cancel(
            &runtime,
            &settings().payments,
            &PublicUrls::default(),
            t,
            ACTOR,
            order,
            &CancelInput::default(),
        )
        .await
        .unwrap();
        assert!(out.refund.is_none(), "no money is left to return");
        let detail = admin_order(&runtime, t, order).await;
        assert_eq!(detail["refunds"].as_array().unwrap().len(), 1);
        let credited: Vec<i64> = detail["invoices"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|i| i["kind"] == "credit_note")
            .map(|i| i["total"]["amount_minor"].as_i64().unwrap())
            .collect();
        assert_eq!(credited.len(), notes);
        assert_eq!(credited.iter().sum::<i64>(), -total);
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_withdrawal_names_the_goods_no_money_is_left_for(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "withdrawal-no-money").await;
    let t = s.shop.tenant;
    let (order, _) = paid_by_transfers(&runtime, &s, false, |_| [10_000]).await;
    ship_and_deliver(&runtime, &s, order).await;
    run(&runtime, t, async |tx| {
        let c = ctx(tx, s.shop.cz).await;
        let input = DeclareInput {
            lines: refunds::full_input(tx, order).await?.lines,
            iban: Some("CZ6508000000192000145399".into()),
            note: None,
            confirm: true,
        };
        withdrawals::declare(tx, &c, order, &input, "account").await
    })
    .await
    .unwrap();
    let due = async || {
        run(&runtime, t, async |tx| {
            let domains = platform::config::DomainConfig::from_env(platform::config::AppEnv::Dev);
            let home = commerce::todo::todo(
                tx,
                &settings().payments,
                &domains.unwrap(),
                &Default::default(),
            )
            .await?;
            let filter = orders::OrderFilter::default();
            let (listed, _) = orders::admin_list(tx, &filter, None, 50).await?;
            let row = listed.into_iter().find(|o| o.order.id == order).unwrap();
            let deadline = withdrawals::list(tx, &Default::default(), None, None)
                .await?
                .items[0]
                .refund_due_at;
            assert_eq!(home.next_refund_due_at, row.return_due_at, "one rule");
            assert!(row.return_due_at.is_none_or(|at| at == deadline));
            Ok((
                home.withdrawals,
                row.open_return,
                row.return_due_at.is_some(),
            ))
        })
        .await
        .unwrap()
    };
    assert_eq!(due().await, (1, true, true), "money is owed for it");
    use_up_the_money(&runtime, t, order).await;
    assert_eq!(
        due().await,
        (1, true, false),
        "still open, but there is no money left to be late with"
    );
    let open = run(&runtime, t, async |tx| {
        Ok(withdrawals::list(tx, &Default::default(), None, None)
            .await?
            .items)
    })
    .await
    .unwrap();
    assert!(!open[0].owed);
    let withdrawal = serde_json::to_value(&open[0]).unwrap();
    assert_eq!(
        withdrawal["refunded_elsewhere"], 2,
        "not the piece of the second line"
    );
    assert_eq!(withdrawal["refund"], "nothing_left");
    assert_eq!(withdrawal["amount"], Value::Null);
    assert_eq!(withdrawal["rest"], Value::Null);
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_failed_refund_counts_for_a_withdrawal_only_with_its_own_pieces(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "failed-pieces").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    ship_and_deliver(&runtime, &s, order).await;
    let lines = run(&runtime, t, async |tx| {
        Ok(refunds::full_input(tx, order).await?.lines)
    })
    .await
    .unwrap();
    let one_of = |i: usize| RefundLine {
        order_line_id: lines[i].order_line_id,
        quantity: 1,
    };
    let both = RefundInput {
        lines: vec![one_of(0), one_of(1)],
        iban: Some("CZ6508000000192000145399".into()),
        ..RefundInput::default()
    };
    refund(&runtime, t, order, both).await.unwrap();
    let withdrawal = run(&runtime, t, async |tx| {
        sqlx::query("UPDATE refunds SET status = 'failed' WHERE order_id = $1")
            .bind(order)
            .execute(&mut **tx)
            .await?;
        let c = ctx(tx, s.shop.cz).await;
        let input = DeclareInput {
            lines: vec![one_of(1)],
            iban: Some("CZ6508000000192000145399".into()),
            note: None,
            confirm: true,
        };
        withdrawals::declare(tx, &c, order, &input, "account").await?;
        Ok(withdrawals::list(tx, &Default::default(), None, None)
            .await?
            .items
            .remove(0))
    })
    .await
    .unwrap();
    let whole_line: i64 = run(&runtime, t, async |tx| {
        Ok(
            sqlx::query_scalar("SELECT total_minor FROM order_lines WHERE id = $1")
                .bind(lines[1].order_line_id)
                .fetch_one(&mut **tx)
                .await?,
        )
    })
    .await
    .unwrap();
    assert_eq!(lines[1].quantity, 1, "the second line has a single piece");
    assert_eq!(withdrawal.refund_failed, 1);
    assert_eq!(
        withdrawal.failed_amount.unwrap().amount_minor,
        whole_line,
        "not the money of the other piece in the same refund"
    );
    assert!(withdrawal.owed, "the failed refund is still to be paid out");
}

#[sqlx::test(migrations = "../../migrations")]
async fn shipping_alone_is_still_owed_for_a_withdrawal_whose_goods_are_refunded(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "shipping-owed").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    ship_and_deliver(&runtime, &s, order).await;
    let iban = Some("CZ6508000000192000145399".to_owned());
    let everything = run(&runtime, t, async |tx| refunds::full_input(tx, order).await)
        .await
        .unwrap();
    let shipping = run(&runtime, t, async |tx| {
        let c = ctx(tx, s.shop.cz).await;
        let input = DeclareInput {
            lines: everything.lines.clone(),
            iban: iban.clone(),
            note: None,
            confirm: true,
        };
        withdrawals::declare(tx, &c, order, &input, "account").await?;
        Ok(orders::view(tx, order).await?.shipping_total.amount_minor)
    })
    .await
    .unwrap();
    assert!(shipping > 0);
    let goods = RefundInput {
        lines: everything.lines.clone(),
        iban: iban.clone(),
        ..RefundInput::default()
    };
    refund(&runtime, t, order, goods).await.unwrap();
    let set_refunds = async |status: &'static str| {
        run(&runtime, t, async |tx| {
            sqlx::query("UPDATE refunds SET status = $2 WHERE order_id = $1")
                .bind(order)
                .bind(status)
                .execute(&mut **tx)
                .await?;
            Ok(withdrawals::list(tx, &Default::default(), None, None)
                .await?
                .items
                .remove(0))
        })
        .await
        .unwrap()
    };
    let minor = |m: &Option<commerce::money::MoneyView>| m.as_ref().map(|m| m.amount_minor);

    let open = set_refunds("succeeded").await;
    assert!(open.owed, "the goods are refunded, the shipping is not");
    assert_eq!(minor(&open.amount), Some(shipping));
    let rest = open.rest.unwrap();
    assert!(rest.lines.is_empty() && rest.shipping);

    refund(&runtime, t, order, RefundInput { iban, ..rest })
        .await
        .unwrap();
    let done = set_refunds("succeeded").await;
    assert_eq!((done.owed, minor(&done.amount)), (false, None));

    let failed = set_refunds("failed").await;
    let total = run(&runtime, t, async |tx| {
        Ok(orders::view(tx, order).await?.total.amount_minor)
    })
    .await
    .unwrap();
    assert!(failed.owed);
    assert_eq!(
        minor(&failed.failed_amount),
        Some(total),
        "goods and shipping"
    );
    run(&runtime, t, async |tx| {
        sqlx::query(
            "UPDATE refunds SET status = 'succeeded'
             WHERE id = (SELECT id FROM refunds WHERE order_id = $1 ORDER BY created_at LIMIT 1)",
        )
        .bind(order)
        .execute(&mut **tx)
        .await?;
        let w = withdrawals::list(tx, &Default::default(), None, None)
            .await?
            .items
            .remove(0);
        assert_eq!((w.owed, w.refund_failed), (true, 0));
        assert_eq!(
            minor(&w.failed_amount),
            Some(shipping),
            "only its payout failed"
        );
        Ok(())
    })
    .await
    .unwrap();
}

#[sqlx::test(migrations = "../../migrations")]
async fn two_withdrawals_of_one_order_show_together_what_is_owed(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "two-withdrawals").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    ship_and_deliver(&runtime, &s, order).await;
    let iban = Some("CZ6508000000192000145399".to_owned());
    let everything = run(&runtime, t, async |tx| refunds::full_input(tx, order).await)
        .await
        .unwrap();
    let mut others = everything.lines.clone();
    let shared = others.iter_mut().find(|l| l.quantity == 2).unwrap();
    shared.quantity = 1;
    let one = vec![*shared];
    for lines in [&one, &others] {
        run(&runtime, t, async |tx| {
            let c = ctx(tx, s.shop.cz).await;
            let input = DeclareInput {
                lines: lines.clone(),
                iban: iban.clone(),
                note: None,
                confirm: true,
            };
            withdrawals::declare(tx, &c, order, &input, "account").await
        })
        .await
        .unwrap();
    }
    let (total, shipping) = run(&runtime, t, async |tx| {
        let o = orders::view(tx, order).await?;
        Ok((o.total.amount_minor, o.shipping_total.amount_minor))
    })
    .await
    .unwrap();
    let pay_back = async |lines: &[RefundLine], shipping: bool| {
        let input = RefundInput {
            lines: lines.to_vec(),
            shipping,
            iban: iban.clone(),
            ..RefundInput::default()
        };
        let done = refund(&runtime, t, order, input).await.unwrap();
        done.plan.amount.amount_minor
    };
    let shown = async |failed: i64| {
        run(&runtime, t, async |tx| {
            sqlx::query(
                "UPDATE refunds SET status = CASE WHEN n.at > n.of - $2 THEN 'failed' ELSE 'succeeded' END
                 FROM (SELECT id, row_number() OVER (ORDER BY created_at) AS at, count(*) OVER () AS of
                       FROM refunds WHERE order_id = $1) n
                 WHERE n.id = refunds.id",
            )
            .bind(order)
            .bind(failed)
            .execute(&mut **tx)
            .await?;
            let open = withdrawals::for_order(tx, order).await?;
            let minor = |m: &Option<commerce::money::MoneyView>| m.as_ref().map(|m| m.amount_minor);
            Ok(open
                .iter()
                .map(|w| (minor(&w.amount), minor(&w.failed_amount)))
                .collect::<Vec<_>>())
        })
        .await
        .unwrap()
    };

    let first = pay_back(&one, false).await;
    assert_eq!(
        shown(0).await,
        [(None, None), (Some(total - first), None)],
        "the piece refunded from the order settles the older withdrawal"
    );
    pay_back(&others, false).await;
    assert_eq!(shown(0).await, [(None, None), (Some(shipping), None)]);
    pay_back(&[], true).await;
    assert_eq!(shown(0).await, [(None, None), (None, None)]);
    assert_eq!(shown(1).await, [(None, None), (None, Some(shipping))]);
    assert_eq!(
        shown(3).await,
        [(None, Some(first)), (None, Some(total - first))]
    );
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_returned_parcel_receives_open_withdrawals_and_payout_retries_are_single(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "wp12-parcel").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    ship_and_deliver(&runtime, &s, order).await;
    let w = run(&runtime, t, async |tx| {
        let c = ctx(tx, s.shop.cz).await;
        let f = withdrawals::form(tx, order).await?;
        withdrawals::declare(
            tx,
            &c,
            order,
            &DeclareInput {
                lines: vec![RefundLine {
                    order_line_id: f.lines[1].order_line_id,
                    quantity: 1,
                }],
                iban: Some("CZ6508000000192000145399".into()),
                note: None,
                confirm: true,
            },
            "account",
        )
        .await
    })
    .await
    .unwrap();
    // The parcel comes back before the withdrawn goods were recorded: they came with it.
    run(&runtime, t, async |tx| {
        fulfillment::returned_to_sender(tx, ACTOR, order, Utc::now()).await
    })
    .await
    .unwrap();
    let received = run(&runtime, t, async |tx| withdrawals::get(tx, w.id).await)
        .await
        .unwrap();
    assert!(received.goods_received_at.is_some());
    let urls = PublicUrls::default();
    let out = withdrawals::refund(&runtime, &settings().payments, &urls, t, ACTOR, w.id)
        .await
        .unwrap();
    assert!(out.credit_note_id.is_some());

    // The provider later reports the payout failed: the credit note stands, the money is owed.
    let mut tx = tenant_tx(&runtime, t).await.unwrap();
    sqlx::query("UPDATE refunds SET status = 'failed' WHERE id = $1")
        .bind(out.refund.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let again = refunds::retry(
        &runtime,
        &settings().payments,
        &urls,
        t,
        ACTOR,
        out.refund.id,
    )
    .await
    .unwrap();
    assert_eq!(again.amount_minor, out.refund.amount_minor);
    // One live payout per documented refund: retrying again is refused.
    let twice = refunds::retry(
        &runtime,
        &settings().payments,
        &urls,
        t,
        ACTOR,
        out.refund.id,
    )
    .await;
    assert!(
        matches!(
            twice,
            Err(Error::Conflict {
                code: "retry_in_progress",
                ..
            })
        ),
        "{twice:?}"
    );
    let mut tx = tenant_tx(&runtime, t).await.unwrap();
    let notes: i64 = sqlx::query_scalar("SELECT count(*) FROM invoices WHERE kind = 'credit_note'")
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(notes, 1, "no second accounting correction");
    drop(tx);
    let settled = run(&runtime, t, async |tx| withdrawals::get(tx, w.id).await)
        .await
        .unwrap();
    assert_eq!(settled.amount, Some(out.plan.amount), "the retried payout");
}

#[sqlx::test(migrations = "../../migrations")]
async fn an_unconfirmed_payout_is_not_documented_as_done(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "wp12-unacked").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, order, Utc::now())
        .await
        .unwrap();
    let urls = PublicUrls::default();
    let input = run(&runtime, t, async |tx| refunds::full_input(tx, order).await)
        .await
        .unwrap();
    let out = refunds::refund_order(
        &runtime,
        &settings().payments,
        &urls,
        t,
        ACTOR,
        order,
        None,
        &input,
    )
    .await
    .unwrap();
    // As if the provider never acknowledged it (a crash before submission).
    let mut tx = tenant_tx(&runtime, t).await.unwrap();
    sqlx::query(
        "UPDATE refunds SET status = 'pending', provider_ref = NULL, finalized_at = NULL
         WHERE id = $1",
    )
    .bind(out.refund.id)
    .execute(&mut *tx)
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let early = refunds::finalize(&runtime, &urls, t, out.refund.id, ACTOR).await;
    assert!(matches!(early, Err(Error::Unavailable(_))), "{early:?}");
}

#[sqlx::test(migrations = "../../migrations")]
async fn a_duplicate_payment_is_returned_and_the_exception_closes_when_settled(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "wp12-dup").await;
    let t = s.shop.tenant;
    let (order, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    // A second (duplicate) successful payment of the same order.
    let mut tx = tenant_tx(&runtime, t).await.unwrap();
    let dup: Uuid = sqlx::query_scalar(
        "INSERT INTO payment_attempts (tenant_id, order_id, method, status, amount_minor,
             currency, completed_at, cod_status, tender, collector)
         SELECT tenant_id, order_id, 'cod', 'succeeded', amount_minor, currency, now(),
                'collected', 'cash', 'merchant'
         FROM payment_attempts WHERE id = $1 RETURNING id",
    )
    .bind(attempt)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
    sqlx::query("UPDATE orders SET exception = 'duplicate_payment' WHERE id = $1")
        .bind(order)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let urls = PublicUrls::default();
    let out = refunds::refund_exception(&runtime, &settings().payments, &urls, t, ACTOR, order)
        .await
        .unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].attempt_id, dup);
    let mut tx = tenant_tx(&runtime, t).await.unwrap();
    let resolved: bool =
        sqlx::query_scalar("SELECT exception_resolved_at IS NOT NULL FROM orders WHERE id = $1")
            .bind(order)
            .fetch_one(&mut *tx)
            .await
            .unwrap();
    assert!(resolved);
    // The retained payment is untouched.
    let status: String = sqlx::query_scalar("SELECT payment_status FROM orders WHERE id = $1")
        .bind(order)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
    assert_eq!(status, "paid");
}
