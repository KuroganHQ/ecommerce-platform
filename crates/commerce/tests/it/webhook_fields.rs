use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use chrono::Utc;
use commerce::catalog::products::{self, product_input};
use commerce::customers::{self, MagicLinkRequest};
use commerce::inventory::{self, LevelSettings};
use commerce::payments::MethodKind;
use commerce::refunds::{self, CancelInput};
use commerce::storefront::{self, PublicUrls};
use commerce::webhooks::{EVENTS, PERSONAL_DATA};
use commerce::{capability, invoicing};
use regex::Regex;
use serde_json::Value;
use sqlx::PgPool;

use crate::audit_actions::{arguments, rust_sources};
use crate::fulfillment::{pay, place, rates, refund_all, run, settings, setup, ship_and_deliver};

const ACTOR: &str = "tester";
const ABOUT_NO_PERSON: &[&str] = &[
    "after",
    "allow_backorder",
    "available",
    "before",
    "carrier",
    "currency",
    "customer_id",
    "full",
    "kind",
    "number",
    "on_hand",
    "order_id",
    "product_id",
    "quantity",
    "ref_id",
    "ref_type",
    "refunded_minor",
    "reserved",
    "shipment_id",
    "total_minor",
    "track",
    "variant_id",
];

fn fields(value: &Value, out: &mut BTreeSet<String>) {
    for (name, inner) in value.as_object().into_iter().flatten() {
        out.insert(name.clone());
        fields(inner, out);
    }
}

fn check(sent: &BTreeMap<String, BTreeSet<String>>) {
    let personal = |event: &str, field: &str| {
        let mut marked = PERSONAL_DATA.iter();
        marked.any(|(e, f, why)| *e == event && *f == field && !why.is_empty())
    };
    for (event, fields) in sent {
        let undecided: Vec<_> = fields
            .iter()
            .filter(|f| !ABOUT_NO_PERSON.contains(&f.as_str()) && !personal(event, f))
            .collect();
        assert!(
            undecided.is_empty(),
            "{event} sends {undecided:?}: put a name, contact, address, tracking number or the like \
             into PERSONAL_DATA, and anything else into ABOUT_NO_PERSON"
        );
    }
}

#[sqlx::test(migrations = "../../migrations")]
async fn every_field_that_is_sent_is_known_to_be_personal_or_not(db: PgPool) {
    let runtime = testkit::runtime_pool(&db, 4).await;
    let s = setup(&runtime, "webhook-fields").await;
    let t = s.shop.tenant;
    let (paid, attempt) = place(&runtime, &s, MethodKind::BankTransfer).await;
    pay(&runtime, t, attempt).await;
    invoicing::issue(&runtime, &rates(), t, paid, Utc::now())
        .await
        .unwrap();
    ship_and_deliver(&runtime, &s, paid).await;
    refund_all(&runtime, t, paid).await.unwrap();
    let (unpaid, _) = place(&runtime, &s, MethodKind::BankTransfer).await;
    let input = CancelInput {
        reason: None,
        iban: None,
    };
    let (payments, urls) = (settings().payments, PublicUrls::default());
    refunds::cancel(&runtime, &payments, &urls, t, ACTOR, unpaid, &input)
        .await
        .unwrap();
    let product = testkit::catalog::product(&runtime, t, "FIELDS", 1).await;
    run(&runtime, t, async |tx| {
        let level = LevelSettings {
            track: true,
            allow_backorder: true,
        };
        inventory::update_settings(tx, ACTOR, product.variants[0].id, &level).await?;
        products::replace(tx, ACTOR, product.id, &product_input(&product)).await?;
        products::delete(tx, ACTOR, product.id).await?;
        let market = s.shop.cz;
        let ctx = storefront::context(tx, &urls, market, None, Utc::now()).await?;
        let link = MagicLinkRequest {
            email: "jana@example.test".into(),
            redirect: None,
        };
        customers::request_magic_link(tx, &ctx, &link, None).await?;
        let token = capability::mint();
        sqlx::query("UPDATE customer_magic_links SET token_hash = $1")
            .bind(&token.hash)
            .execute(&mut **tx)
            .await?;
        customers::consume_magic_link(tx, &ctx, &token.token, None).await
    })
    .await
    .unwrap();

    let published: Vec<(String, Value)> =
        sqlx::query_as("SELECT type, payload FROM queue.outbox WHERE tenant_id = $1")
            .bind(t)
            .fetch_all(&db)
            .await
            .unwrap();
    let mut sent: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (event, payload) in published {
        if EVENTS.contains(&event.as_str()) {
            fields(&payload, sent.entry(event).or_default());
        }
    }
    let seen: BTreeSet<&str> = sent.keys().map(String::as_str).collect();
    assert_eq!(
        seen,
        BTreeSet::from(EVENTS),
        "every event is published here"
    );
    check(&sent);
    for (event, field, _) in PERSONAL_DATA {
        assert!(
            sent[event].contains(field),
            "{event} no longer sends {field}"
        );
    }
}

#[test]
fn every_publisher_in_the_code_sends_only_known_fields() {
    let mut sources = Vec::new();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    rust_sources(&src, &mut sources);
    let call = Regex::new(r"publish\(").unwrap();
    let key = Regex::new(r#""([a-z_]+)":"#).unwrap();
    let constants = [
        ("orders::CREATED_EVENT", "order.created"),
        ("SHIPPED_EVENT", "order.shipped"),
        ("REFUNDED_EVENT", "order.refunded"),
        ("CANCELLED_EVENT", "order.cancelled"),
        ("PAID_EVENT", "order.paid"),
    ];
    let mut sent: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut publishers = 0;
    for (path, source) in &sources {
        for found in call.find_iter(source) {
            if source[..found.end()].ends_with("fn publish(") {
                continue;
            }
            let mut args = arguments(&source[found.end() - 1..]);
            args.retain(|a| !a.is_empty());
            let [_, event, payload] = args[..] else {
                continue;
            };
            let literal = EVENTS.iter().copied().find(|e| event == format!("{e:?}"));
            let named = constants.iter().find(|(c, _)| event.ends_with(c));
            let customer = path.ends_with("customers.rs") && event == "CREATED_EVENT";
            let known = literal
                .or(named.map(|(_, event)| *event))
                .or(customer.then_some("customer.created"));
            if let Some(event) = known {
                publishers += 1;
                let names = key.captures_iter(payload).map(|c| c[1].to_owned());
                sent.entry(event.to_owned()).or_default().extend(names);
            }
        }
    }
    let seen: BTreeSet<&str> = sent.keys().map(String::as_str).collect();
    assert_eq!(seen, BTreeSet::from(EVENTS));
    assert!(publishers >= 13, "found only {publishers} publishers");
    check(&sent);
}
