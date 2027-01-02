//! Customers, newsletter decisions and finished orders. Nobody gets a message and no order here is
//! processed.

use std::collections::HashSet;

use chrono::Utc;
use platform::Error;
use platform::db::TenantTx;
use serde::Serialize;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Done, Mapped, Outcome, Writer, cut, cut_opt, exists, key};
use crate::consent::{self, ConsentPurpose, Subject};
use crate::customers::{self, AddressInput};
use crate::money::Currency;
use crate::moving::decimal::Decimal;
use crate::moving::internal;
use crate::moving::record::{
    Address, Charge, Customer, Data, Decision, Line, Marketing, Order, Record,
};
use crate::moving::report::PartReport;
use crate::portability::import_subscribers::{self as subscribers, Evidence, Outcome as Joined};
use crate::portability::imports::Defaults;
use crate::portability::table;
use crate::privacy::ERASED_EMAIL;

const MAX_LINES: usize = 500;

/// What the archive keeps beside its columns, as the old shop stated it.
#[derive(Debug, Serialize)]
struct Details<'a> {
    /// The number the customer knows, when the archive had to keep the order under another.
    #[serde(skip_serializing_if = "Option::is_none")]
    number: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shipping: Option<Amount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    payment: Option<Amount>,
    #[serde(skip_serializing_if = "Option::is_none")]
    discount_minor: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tax_minor: Option<i64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    refunds: Vec<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    billing: Option<&'a Address>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery: Option<&'a Address>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
}

#[derive(Debug, Serialize)]
struct Amount {
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    amount_minor: Option<i64>,
}

fn email(v: &str) -> Option<String> {
    table::email(v).ok().filter(|e| e != ERASED_EMAIL)
}

fn phone(v: Option<&String>) -> Option<String> {
    v.and_then(|p| table::phone(p.trim()).ok())
}

fn line(l: &Line, exponent: u32) -> Option<Value> {
    let total = l.total.and_then(|t| t.minor(exponent));
    let unit = l.unit_price.and_then(|u| u.minor(exponent));
    let whole = l.quantity.whole().filter(|q| (1..=100_000).contains(q));
    let (name, quantity, unit) = match whole {
        Some(q) => (l.name.clone(), q, unit.or(total.map(|t| t / q))),
        // The archive counts pieces: 1.5 m of cloth is one line of that length.
        None => (format!("{} ({}×)", l.name, l.quantity), 1, total.or(unit)),
    };
    Some(json!({
        "sku": l.sku,
        "name": cut(&name, 300),
        "quantity": quantity,
        "unit_price_minor": unit?,
    }))
}

impl Writer {
    pub(super) async fn look_at_people(
        &self,
        tx: &mut TenantTx,
        records: &[Record],
        fresh: &[&Record],
        part: &mut PartReport,
    ) -> Result<(), Error> {
        for record in records {
            if let Data::Order(o) = &record.data {
                let minor = o.total.minor(exponent(&o.currency)).unwrap_or(0);
                *part.sums.entry(cut(&o.currency, 3)).or_default() += minor;
                part.from = Some(part.from.map_or(o.placed_at, |t| t.min(o.placed_at)));
                part.to = Some(part.to.map_or(o.placed_at, |t| t.max(o.placed_at)));
            }
        }
        let emails: Vec<String> = fresh
            .iter()
            .filter_map(|r| match &r.data {
                Data::Customer(c) => email(&c.email),
                _ => None,
            })
            .collect();
        let here: HashSet<String> =
            sqlx::query_scalar!("SELECT email FROM customers WHERE email = ANY($1)", &emails)
                .fetch_all(&mut **tx)
                .await?
                .into_iter()
                .collect();
        for record in fresh {
            let out = match &record.data {
                Data::Customer(c) => match email(&c.email) {
                    None => Outcome::left_out("customer_without_email", ""),
                    Some(e) if here.contains(&e) => Outcome::of(Done::Adopted),
                    Some(_) => Outcome::of(Done::Created),
                },
                Data::Marketing(m) => match m.decision {
                    Decision::Unproven => Outcome::left_out("consent_unproven", ""),
                    Decision::Granted { .. } => Outcome::of(Done::Created),
                    Decision::Refused { .. } => {
                        let mut out = Outcome::of(Done::Created);
                        out.note("consent_refused", "");
                        out
                    }
                },
                Data::Order(o) if o.email.is_none() && o.customer.is_none() => {
                    Outcome::left_out("order_without_email", o.number.as_str())
                }
                _ => Outcome::of(Done::Created),
            };
            out.add_to(part);
        }
        Ok(())
    }

    pub(super) async fn customer(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        c: &Customer,
    ) -> Result<Outcome, Error> {
        if let Some(Mapped {
            entity: Some(id), ..
        }) = self.mapped(tx, "customer", &record.id).await?
        {
            return Ok(if exists(tx, "customer", id).await? {
                Outcome::of(Done::Same)
            } else {
                Outcome::left_out("deleted_here", "")
            });
        }
        let Some(email) = email(&c.email) else {
            return Ok(Outcome::left_out("customer_without_email", ""));
        };
        let locale = c.locale.as_ref().and_then(|l| table::locale(l).ok());
        let name = cut_opt(c.name.as_ref(), 200);
        let made = sqlx::query_scalar!(
            "INSERT INTO customers (tenant_id, email, name, phone, locale)
             VALUES ($1, $2, $3, $4, coalesce($5, $6))
             ON CONFLICT ON CONSTRAINT customers_email_unique DO NOTHING
             RETURNING id",
            tx.tenant_id(),
            email,
            name,
            phone(c.phone.as_ref()),
            locale,
            self.locale
        )
        .fetch_optional(&mut **tx)
        .await?;
        let mut out = Outcome::of(Done::Created);
        let id = match made {
            Some(id) => {
                for address in &c.addresses {
                    match address_input(address, name.as_deref()) {
                        Some(input) => match customers::add_address(tx, id, &input).await {
                            Ok(_) => {}
                            Err(Error::Validation { .. }) => out.note("address_incomplete", ""),
                            Err(e) => return Err(e),
                        },
                        None => out.note("address_incomplete", ""),
                    }
                }
                id
            }
            None => {
                out.done = Done::Adopted;
                sqlx::query_scalar!("SELECT id FROM customers WHERE email = $1", email)
                    .fetch_one(&mut **tx)
                    .await?
            }
        };
        self.map(tx, "customer", &record.id, Some(id), &json!({}))
            .await?;
        Ok(out)
    }

    pub(super) async fn marketing(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        m: &Marketing,
    ) -> Result<Outcome, Error> {
        let Some(email) = email(&m.email) else {
            return Ok(Outcome::left_out("customer_without_email", ""));
        };
        // One person has one decision, whatever id a list gives them.
        let known = self.mapped(tx, "marketing", &email).await?;
        if let Some(Mapped {
            entity: Some(id), ..
        }) = &known
            && !exists(tx, "marketing", *id).await?
        {
            return Ok(Outcome::left_out("deleted_here", ""));
        }
        let was_refused = known.as_ref().is_some_and(|k| k.wrote["refused"] == true);
        let defaults = Defaults {
            market_id: self.market_id,
            locale: self.locale.clone(),
            now: Utc::now(),
        };
        let input = |evidence| subscribers::Record {
            email: email.clone(),
            locale: m.locale.as_ref().and_then(|l| table::locale(l).ok()),
            evidence,
        };
        let (out, refused) = match &m.decision {
            Decision::Unproven => {
                return Ok(Outcome::left_out("consent_unproven", ""));
            }
            Decision::Granted { at, source } => {
                let evidence = Evidence {
                    at: *at,
                    source: cut(source, 200),
                    ip: None,
                    text_version: None,
                };
                let record = input(Some(evidence));
                let (_, joined) = subscribers::apply(tx, &record, &defaults, self.move_id).await?;
                let done = match (joined, &known) {
                    (Joined::Subscribed, _) => Done::Created,
                    (_, Some(_)) => Done::Same,
                    _ => Done::Adopted,
                };
                (Outcome::of(done), was_refused)
            }
            // A refusal we wrote already must not undo what the person decided here since.
            Decision::Refused { .. } if was_refused => (Outcome::of(Done::Same), true),
            Decision::Refused { at } => {
                let at = at.unwrap_or_else(Utc::now);
                subscribers::apply(tx, &input(None), &defaults, self.move_id).await?;
                let subject = Subject::Email(email.clone());
                let applied = consent::record_imported_refusal(
                    tx,
                    &subject,
                    ConsentPurpose::EmailMarketing,
                    at,
                )
                .await?;
                let mut out = Outcome::of(if applied { Done::Created } else { Done::Same });
                out.note("consent_refused", "");
                (out, true)
            }
        };
        let id = sqlx::query_scalar!("SELECT id FROM subscribers WHERE email = $1", email)
            .fetch_one(&mut **tx)
            .await?;
        let wrote = json!({ "refused": refused });
        self.map(tx, "marketing", &email, Some(id), &wrote).await?;
        if record.id != email {
            self.map(tx, "marketing", &record.id, Some(id), &wrote)
                .await?;
        }
        Ok(out)
    }

    pub(super) async fn order(
        &self,
        tx: &mut TenantTx,
        record: &Record,
        o: &Order,
    ) -> Result<Outcome, Error> {
        let known = match self.mapped(tx, "order", &record.id).await? {
            Some(Mapped {
                entity: Some(id),
                wrote,
            }) => {
                let here =
                    sqlx::query_scalar!("SELECT email FROM archived_orders WHERE id = $1", id)
                        .fetch_optional(&mut **tx)
                        .await?;
                match here {
                    None => return Ok(Outcome::left_out("deleted_here", o.number.as_str())),
                    // The person asked to be forgotten; the old shop does not bring them back.
                    Some(email) if email == ERASED_EMAIL => return Ok(Outcome::of(Done::Same)),
                    Some(_) => Some((id, wrote)),
                }
            }
            _ => None,
        };
        let exponent = exponent(&o.currency);
        let Ok(currency) = table::currency(&o.currency) else {
            return Ok(Outcome::left_out(
                "order_currency_unreadable",
                o.number.as_str(),
            ));
        };
        let Some(total) = o.total.minor(exponent).filter(|t| *t >= 0) else {
            return Ok(Outcome::left_out(
                "order_total_unreadable",
                o.number.as_str(),
            ));
        };
        let customer = match &o.customer {
            Some(id) => self.target(tx, "customer", id).await?,
            None => None,
        };
        let mut address = o.email.as_deref().and_then(email);
        if address.is_none()
            && let Some(id) = customer
        {
            address = sqlx::query_scalar!("SELECT email FROM customers WHERE id = $1", id)
                .fetch_optional(&mut **tx)
                .await?;
        }
        let Some(email) = address else {
            return Ok(Outcome::left_out("order_without_email", o.number.as_str()));
        };
        let mut out = Outcome::of(Done::Created);
        let mut lines: Vec<Value> = o.lines.iter().filter_map(|l| line(l, exponent)).collect();
        if lines.len() < o.lines.len() || lines.len() > MAX_LINES {
            out.note("order_line_left_out", o.number.as_str());
            lines.truncate(MAX_LINES);
        }
        let shown = cut(&o.number, 64);
        if shown.is_empty() {
            return Ok(Outcome::left_out("row_incomplete", record.id.as_str()));
        }
        let number = match &known {
            Some((id, _)) => {
                sqlx::query_scalar!("SELECT number FROM archived_orders WHERE id = $1", id)
                    .fetch_one(&mut **tx)
                    .await?
            }
            None => self.free_number(tx, &shown).await?,
        };
        let person = o.billing.as_ref().or(o.delivery.as_ref());
        let name = person.and_then(|a| cut_opt(a.name.as_ref().or(a.company.as_ref()), 200));
        let charge = |c: &Charge| Amount {
            name: cut(&c.name, 200),
            amount_minor: c.amount.and_then(|a| a.minor(exponent)),
        };
        let minor = |d: Option<Decimal>| d.and_then(|d| d.minor(exponent));
        let details = Details {
            number: (number != shown).then_some(&shown),
            shipping: o.shipping.as_ref().map(charge),
            payment: o.payment.as_ref().map(charge),
            discount_minor: minor(o.discount),
            tax_minor: minor(o.tax),
            refunds: o
                .refunds
                .iter()
                .filter_map(|r| {
                    let amount = r.amount.minor(exponent)?;
                    Some(json!({ "at": r.at, "amount_minor": amount, "reason": r.reason }))
                })
                .collect(),
            billing: o.billing.as_ref(),
            delivery: o.delivery.as_ref(),
            note: cut_opt(o.note.as_ref(), 2000),
        };
        let row = json!({
            "placed_at": o.placed_at,
            "email": email,
            "total": total,
            "currency": currency,
            "status": o.status,
            "lines": lines,
            "details": serde_json::to_value(&details).map_err(internal)?,
        });
        let digest = key_of(&row);
        if let Some((_, wrote)) = &known
            && wrote["digest"] == digest
        {
            return Ok(Outcome::of(Done::Same));
        }
        let archived = person.and_then(|a| {
            Some(json!({
                "name": name,
                "company": a.company,
                "street": a.street.as_ref()?,
                "city": a.city.as_ref()?,
                "postal_code": a.postal_code.as_ref()?,
                "country": a.country.as_ref()?,
            }))
        });
        let id = known.as_ref().map_or_else(crate::id::new_id, |(id, _)| *id);
        sqlx::query!(
            "INSERT INTO archived_orders (id, tenant_id, number, placed_at, email, customer_id, name,
                                          phone, currency, total_minor, status_label, address,
                                          lines, details)
             VALUES ($1, $2, $3, $4, $5, coalesce($6, (SELECT id FROM customers WHERE email = $5)),
                     $7, $8, $9, $10, $11, $12, $13, $14)
             ON CONFLICT (id) DO UPDATE SET
                 placed_at = EXCLUDED.placed_at, email = EXCLUDED.email,
                 customer_id = EXCLUDED.customer_id, name = EXCLUDED.name,
                 phone = EXCLUDED.phone, currency = EXCLUDED.currency,
                 total_minor = EXCLUDED.total_minor, status_label = EXCLUDED.status_label,
                 address = EXCLUDED.address, lines = EXCLUDED.lines, details = EXCLUDED.details,
                 updated_at = now()",
            id,
            tx.tenant_id(),
            number,
            o.placed_at,
            email,
            customer,
            name,
            phone(o.phone.as_ref()),
            currency,
            total,
            cut_opt(o.status.as_ref(), 64),
            archived,
            row["lines"],
            row["details"]
        )
        .execute(&mut **tx)
        .await?;
        self.map(
            tx,
            "order",
            &record.id,
            Some(id),
            &json!({ "digest": digest }),
        )
        .await?;
        if known.is_some() {
            out.done = Done::Updated;
        }
        Ok(out)
    }

    /// The number when nobody has it, else one that says it came with a move.
    async fn free_number(&self, tx: &mut TenantTx, number: &str) -> Result<String, Error> {
        for n in 0..1000 {
            let wanted = match n {
                0 => number.to_owned(),
                1 => format!("M-{}", cut(number, 58)),
                n => format!("M{n}-{}", cut(number, 58)),
            };
            let taken = sqlx::query_scalar!(
                r#"SELECT EXISTS (SELECT 1 FROM archived_orders WHERE number = $1) AS "x!""#,
                wanted
            );
            if !taken.fetch_one(&mut **tx).await? {
                return Ok(wanted);
            }
        }
        Err(internal("no free number for an archived order"))
    }
}

fn key_of(value: &Value) -> String {
    // The `@` makes it a digest.
    key(Uuid::nil(), &format!("{value}@"))
}

fn exponent(currency: &str) -> u32 {
    Currency::parse(currency).map_or(2, Currency::exponent)
}

fn address_input(a: &Address, name: Option<&str>) -> Option<AddressInput> {
    let name = a.name.as_deref().or(name).or(a.company.as_deref())?;
    Some(AddressInput {
        name: cut(name, 200),
        company: cut_opt(a.company.as_ref(), 200),
        street: a.street.clone()?,
        city: a.city.clone()?,
        postal_code: a.postal_code.clone()?,
        country: a.country.clone()?,
        phone: phone(a.phone.as_ref()),
        is_default: false,
    })
}
