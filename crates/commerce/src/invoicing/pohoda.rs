use std::io;

use chrono::{Datelike, NaiveDate};
use platform::Error;
use platform::db::staff_snapshot;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::writer::Writer;
use serde::Deserialize;
use serde_json::json;
use sqlx::PgPool;
use utoipa::ToSchema;
use uuid::Uuid;

use super::document::{DocLine, Document, DocumentKind, LineKind};
use crate::audit;
use crate::company::{VatTreatment, compact};
use crate::list_export::check_rows;
use crate::markets::invalid;
use crate::money::Currency;
use crate::portability::product_file::CsvFormat;
use crate::tax::{self, DistanceSalesMode, TaxRate};

pub const MAX_DOCUMENTS: usize = 5_000;

#[derive(Debug, Clone, Copy, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct PohodaExport {
    /// The first day of issue, in Prague time.
    pub from: NaiveDate,
    /// The last day of issue.
    pub to: NaiveDate,
}

impl PohodaExport {
    pub fn file_name(&self) -> String {
        format!("pohoda-{}-{}.xml", self.from, self.to)
    }
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub document: Document,
    pub ship_to_country: String,
    pub original_taxed_on: Option<NaiveDate>,
}

#[derive(Debug, Clone)]
pub struct StatutoryRate {
    pub country: String,
    pub code: String,
    pub rate: TaxRate,
    pub valid_from: NaiveDate,
}

#[derive(Debug, Clone)]
pub struct Rules {
    pub rates: Vec<StatutoryRate>,
    pub distance_sales: DistanceSalesMode,
}

impl Rules {
    fn code(&self, country: &str, day: NaiveDate, rate: TaxRate) -> Option<&str> {
        let of_country = |r: &&StatutoryRate| r.country == country && r.valid_from <= day;
        self.rates
            .iter()
            .filter(of_country)
            .filter(|r| {
                let newer = |n: &StatutoryRate| n.code == r.code && n.valid_from > r.valid_from;
                r.rate == rate && !self.rates.iter().filter(of_country).any(newer)
            })
            .map(|r| r.code.as_str())
            .next()
    }

    fn oss_country<'a>(&self, e: &'a Entry) -> Option<&'a str> {
        let d = &e.document;
        if !d.vat_payer || d.vat_treatment != VatTreatment::Standard {
            return None;
        }
        let abroad = |country: &'a str| (country != d.supplier.country).then_some(country);
        match &d.vat_country {
            Some(country) => abroad(country),
            None => abroad(&e.ship_to_country).filter(|_| self.taxed_at_destination(e)),
        }
    }

    fn taxed_at_destination(&self, e: &Entry) -> bool {
        let d = &e.document;
        let all_from = |country: &str| {
            d.vat_recap
                .iter()
                .all(|r| self.code(country, e.taxed_on(), r.rate).is_some())
        };
        match (all_from(&d.supplier.country), all_from(&e.ship_to_country)) {
            (true, false) => false,
            (false, true) => true,
            _ => self.distance_sales == DistanceSalesMode::Destination,
        }
    }
}

impl Entry {
    fn taxed_on(&self) -> NaiveDate {
        self.original_taxed_on
            .unwrap_or(self.document.taxable_supply_date)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Edition {
    Czech,
    Slovak,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Level {
    None,
    High,
    Low,
    Third,
}

struct Vat {
    level: Level,
    /// POHODA needs the percent of a rate it does not have for the day (`historyHigh`).
    percent: Option<TaxRate>,
}

impl Vat {
    fn name(&self) -> &'static str {
        match (self.level, self.percent.is_some()) {
            (Level::None, _) => "none",
            (Level::High, false) => "high",
            (Level::Low, false) => "low",
            (Level::Third, false) => "third",
            (Level::High, true) => "historyHigh",
            (Level::Low, true) => "historyLow",
            (Level::Third, true) => "historyThird",
        }
    }
}

struct Taxation<'a> {
    rules: &'a Rules,
    entry: &'a Entry,
    edition: Edition,
    oss: Option<&'a str>,
}

impl Taxation<'_> {
    fn vat(&self, rate: Option<TaxRate>) -> Vat {
        let Some(rate) = rate.filter(|r| *r != TaxRate::ZERO) else {
            return Vat {
                level: Level::None,
                percent: None,
            };
        };
        let d = &self.entry.document;
        let country = self.oss.unwrap_or(&d.supplier.country);
        let known_today = self.rules.code(country, d.taxable_supply_date, rate);
        let level = match self.rules.code(country, self.entry.taxed_on(), rate) {
            Some("standard") | None => Level::High,
            Some("second_reduced") if self.edition == Edition::Slovak && self.oss.is_none() => {
                Level::Third
            }
            Some(_) => Level::Low,
        };
        Vat {
            level,
            percent: (self.oss.is_some() || known_today.is_none()).then_some(rate),
        }
    }
}

struct Seller {
    edition: Edition,
    company_id: String,
}

fn seller(entries: &[Entry]) -> Result<Seller, Error> {
    let of = |e: &Entry| {
        let s = &e.document.supplier;
        (s.country.clone(), compact(Some(&s.company_id)))
    };
    let Some(first) = entries.first().map(of) else {
        return Err(invalid(
            "no_invoices_in_period",
            "no document was issued in the period",
        ));
    };
    if entries.iter().any(|e| of(e) != first) {
        return Err(invalid(
            "pohoda_several_companies",
            "the period has documents of more than one company; a file belongs to one",
        ));
    }
    let edition = match first.0.as_str() {
        "CZ" => Edition::Czech,
        "SK" => Edition::Slovak,
        _ => {
            return Err(invalid(
                "pohoda_other_country",
                "POHODA is for Czech and Slovak companies",
            ));
        }
    };
    Ok(Seller {
        edition,
        company_id: first.1.unwrap_or_default(),
    })
}

/// The ids of the pack and its items must not change between exports: POHODA recognises by them a
/// document it already took over.
pub fn xml(
    shop: Uuid,
    period: &PohodaExport,
    entries: &[Entry],
    rules: &Rules,
) -> Result<Vec<u8>, Error> {
    let seller = seller(entries)?;
    let mut x = Xml(Writer::new_with_indent(Vec::new(), b' ', 2));
    x.pack(shop, period, &seller, entries, rules)
        .map_err(|e| Error::Internal(format!("POHODA export: {e}")))?;
    Ok(x.0.into_inner())
}

struct Xml(Writer<Vec<u8>>);

fn amount(minor: i64) -> String {
    CsvFormat::Comma.amount(minor)
}

fn payment_type(method: &str) -> &'static str {
    match method {
        "cod" => "delivery",
        "bank_transfer" => "draft",
        _ => "creditcard",
    }
}

fn heading(d: &Document, edition: Edition) -> String {
    match (&d.original, edition) {
        (Some(o), Edition::Czech) => format!("Opravný daňový doklad k faktuře {}", o.number),
        (Some(o), Edition::Slovak) => format!("Dobropis k faktúre {}", o.number),
        (None, _) => format!("Objednávka {}", d.order_number),
    }
}

fn cash_rounding(d: &Document) -> Option<(&'static str, i64)> {
    let rounding: i64 = d
        .lines
        .iter()
        .filter(|l| outside_vat(l))
        .map(|l| l.gross_minor)
        .sum();
    let (name, step) = match d.currency {
        Currency::Czk => ("math2one", 100),
        Currency::Eur => ("math5cent", 5),
        _ => return None,
    };
    let exact = d.totals.gross_minor - rounding;
    let rounded = (exact.abs() + step / 2) / step * step * exact.signum();
    (rounding != 0 && rounded == d.totals.gross_minor).then_some((name, rounding))
}

/// Crowns per `amount` of the currency in the Czech edition. In the Slovak one the currency per
/// euro, with the amount 1, as in the vendor's sample `invoice_05_v2.0_CM.xml`.
fn exchange_rate(d: &Document) -> Option<(String, i32)> {
    if let Some(r) = d.czk_recap.as_ref().map(|r| r.rate) {
        let rate = format!("{}.{:03}", r.rate_milli / 1_000, r.rate_milli % 1_000);
        return Some((rate, r.amount));
    }
    let micro = d.eur_recap.as_ref()?.rate.rate_micro;
    Some((format!("{}.{:06}", micro / 1_000_000, micro % 1_000_000), 1))
}

/// POHODA keeps the VAT of the file only on a line whose net price equals its own calculation. From a
/// price with VAT the calculation gives the nearest cent, and the two editions round a tie apart. A
/// line that was divided differently (part of a refunded line) goes by its net price instead.
fn divides_like_pohoda(l: &DocLine) -> bool {
    let rate = i128::from(l.vat_rate.unwrap_or(TaxRate::ZERO).hundredths());
    let (net, gross) = (i128::from(l.net_minor), i128::from(l.gross_minor));
    2 * (net * (10_000 + rate) - gross * 10_000).abs() < 10_000 + rate
}

/// POHODA puts a correction into the corrections of the OSS return by itself, except when it is
/// taxed in the month after the quarter of the sale: then it changes the return of that quarter,
/// which can be filed only until the end of the same month, unless `correctionMOSS` is set.
fn in_the_month_after_the_quarter(sold: NaiveDate, corrected: NaiveDate) -> bool {
    let month = |day: NaiveDate| day.year() * 12 + day.month0().cast_signed();
    month(corrected) == (month(sold) / 3 + 1) * 3
}

fn outside_vat(l: &DocLine) -> bool {
    l.kind == LineKind::Rounding && l.vat_rate.is_none()
}

impl Xml {
    fn node(
        &mut self,
        name: &str,
        children: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<()> {
        self.0.write_event(Event::Start(BytesStart::new(name)))?;
        children(self)?;
        self.0.write_event(Event::End(BytesEnd::new(name)))
    }

    fn text(&mut self, name: &str, value: &str) -> io::Result<()> {
        self.0
            .create_element(name)
            .write_text_content(BytesText::new(value))?;
        Ok(())
    }

    fn words(&mut self, name: &str, value: Option<&str>, longest: usize) -> io::Result<()> {
        let printable = value.unwrap_or_default().chars();
        let text: String = printable
            .filter(|c| !c.is_control())
            .take(longest)
            .collect();
        if text.trim().is_empty() {
            return Ok(());
        }
        self.text(name, text.trim())
    }

    fn reference(&mut self, name: &str, ids: &str) -> io::Result<()> {
        self.node(name, |x| x.text("typ:ids", ids))
    }

    fn pack(
        &mut self,
        shop: Uuid,
        period: &PohodaExport,
        seller: &Seller,
        entries: &[Entry],
        rules: &Rules,
    ) -> io::Result<()> {
        self.0
            .write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))?;
        let id = shop.to_string();
        let note = format!("{} - {}", period.from, period.to);
        let start = BytesStart::new("dat:dataPack").with_attributes([
            (
                "xmlns:dat",
                "http://www.stormware.cz/schema/version_2/data.xsd",
            ),
            (
                "xmlns:inv",
                "http://www.stormware.cz/schema/version_2/invoice.xsd",
            ),
            (
                "xmlns:typ",
                "http://www.stormware.cz/schema/version_2/type.xsd",
            ),
            ("version", "2.0"),
            ("id", id.as_str()),
            ("ico", seller.company_id.as_str()),
            ("application", "E-shop"),
            ("note", note.as_str()),
        ]);
        self.0.write_event(Event::Start(start))?;
        for entry in entries {
            let taxation = Taxation {
                rules,
                entry,
                edition: seller.edition,
                oss: rules.oss_country(entry),
            };
            let item = BytesStart::new("dat:dataPackItem")
                .with_attributes([("version", "2.0"), ("id", entry.document.number.as_str())]);
            self.0.write_event(Event::Start(item))?;
            let invoice = BytesStart::new("inv:invoice").with_attributes([("version", "2.0")]);
            self.0.write_event(Event::Start(invoice))?;
            self.invoice(&taxation)?;
            self.0
                .write_event(Event::End(BytesEnd::new("inv:invoice")))?;
            self.0
                .write_event(Event::End(BytesEnd::new("dat:dataPackItem")))?;
        }
        self.0
            .write_event(Event::End(BytesEnd::new("dat:dataPack")))
    }

    fn invoice(&mut self, t: &Taxation) -> io::Result<()> {
        let d = &t.entry.document;
        let rounding = cash_rounding(d);
        self.node("inv:invoiceHeader", |x| x.header(t))?;
        self.node("inv:invoiceDetail", |x| {
            d.lines
                .iter()
                .filter(|l| rounding.is_none() || !outside_vat(l))
                .try_for_each(|l| x.item(t, l))
        })?;
        self.node("inv:invoiceSummary", |x| x.summary(t, rounding))
    }

    fn header(&mut self, t: &Taxation) -> io::Result<()> {
        let d = &t.entry.document;
        let kind = match (d.kind, t.edition) {
            (DocumentKind::Invoice, _) => "issuedInvoice",
            (DocumentKind::CreditNote, Edition::Czech) => "issuedCorrectiveTax",
            (DocumentKind::CreditNote, Edition::Slovak) => "issuedCreditNotice",
        };
        self.text("inv:invoiceType", kind)?;
        self.node("inv:number", |x| {
            x.0.create_element("typ:numberRequested")
                .with_attribute(("checkDuplicity", "true"))
                .write_text_content(BytesText::new(&d.number))?;
            Ok(())
        })?;
        self.text("inv:symVar", &d.payment.variable_symbol)?;
        if let Some(original) = d.original.as_ref().filter(|_| t.edition == Edition::Slovak) {
            self.text("inv:originalDocumentNumber", &original.number)?;
        }
        self.text("inv:date", &d.issued_on.to_string())?;
        if d.vat_payer {
            self.text("inv:dateTax", &d.taxable_supply_date.to_string())?;
        }
        self.text("inv:dateDue", &d.due_on.to_string())?;
        self.classification(t)?;
        self.text("inv:text", &heading(d, t.edition))?;
        self.node("inv:partnerIdentity", |x| {
            x.node("typ:address", |x| x.buyer(d, t.edition))
        })?;
        self.text("inv:numberOrder", &d.order_number)?;
        self.node("inv:paymentType", |x| {
            x.text("typ:paymentType", payment_type(&d.payment.method))
        })?;
        if let Some(country) = t.oss {
            self.reference("inv:MOSS", country)?;
            if let Some(day) = t.entry.original_taxed_on {
                self.text("inv:dateTaxOriginalDocumentMOSS", &day.to_string())?;
                if in_the_month_after_the_quarter(day, d.taxable_supply_date) {
                    self.text("inv:correctionMOSS", "true")?;
                }
            }
        }
        Ok(())
    }

    /// Left out for OSS: POHODA then takes the one its user has set for OSS documents.
    fn classification(&mut self, t: &Taxation) -> io::Result<()> {
        let d = &t.entry.document;
        if t.oss.is_some() {
            return Ok(());
        }
        if d.vat_treatment == VatTreatment::IntraEuExempt {
            return self.reference("inv:classificationVAT", "UDdodEU");
        }
        let kind = if d.vat_payer { "inland" } else { "nonSubsume" };
        self.node("inv:classificationVAT", |x| {
            x.text("typ:classificationVATType", kind)
        })
    }

    fn buyer(&mut self, d: &Document, edition: Edition) -> io::Result<()> {
        let c = &d.customer;
        let company = c.buyer_company.as_ref();
        let company_name = company.map(|b| b.name.as_str()).or(c.company.as_deref());
        self.words("typ:company", company_name, 255)?;
        self.words("typ:name", Some(&c.name), 64)?;
        self.words("typ:city", Some(&c.city), 45)?;
        self.words("typ:street", Some(&c.street), 64)?;
        self.words("typ:zip", Some(&c.postal_code), 15)?;
        if let Some(b) = company {
            let (tax, vat) = (b.tax_number.as_deref(), b.vat_number.as_deref());
            self.words("typ:ico", b.registration_number.as_deref(), 15)?;
            match edition {
                Edition::Czech => self.words("typ:dic", vat, 18)?,
                Edition::Slovak => {
                    self.words("typ:dic", tax, 18)?;
                    self.words("typ:icDph", vat, 18)?;
                }
            }
        }
        if !c.country.is_empty() {
            self.reference("typ:country", &c.country)?;
        }
        self.words("typ:email", Some(&c.email), 98)
    }

    fn item(&mut self, t: &Taxation, l: &DocLine) -> io::Result<()> {
        let vat = t.vat(l.vat_rate);
        let with_vat = divides_like_pohoda(l);
        let price = if with_vat { l.gross_minor } else { l.net_minor };
        // POHODA multiplies a unit price of two decimals, which must give the exact line total.
        let quantity = i64::from(l.quantity.max(1));
        let (quantity, name) = if price % quantity == 0 {
            (quantity, l.name.clone())
        } else {
            (1, format!("{quantity} × {}", l.name))
        };
        self.node("inv:invoiceItem", |x| {
            x.words("inv:text", Some(&name), 90)?;
            x.text("inv:quantity", &quantity.to_string())?;
            x.text("inv:payVAT", if with_vat { "true" } else { "false" })?;
            x.text("inv:rateVAT", vat.name())?;
            if let Some(percent) = vat.percent {
                x.text("inv:percentVAT", &percent.to_string())?;
            }
            x.node(currency_node(t), |x| {
                x.text("typ:unitPrice", &amount(price / quantity))?;
                x.text("typ:price", &amount(l.net_minor))?;
                x.text("typ:priceVAT", &amount(l.vat_minor))
            })?;
            if t.oss.is_some() {
                x.reference("inv:typeServiceMOSS", "GD")?;
            }
            x.words("inv:code", l.sku.as_deref(), 64)?;
            if outside_vat(l) {
                x.node("inv:classificationVAT", |x| {
                    x.text("typ:classificationVATType", "nonSubsume")
                })?;
            }
            Ok(())
        })
    }

    fn summary(&mut self, t: &Taxation, rounding: Option<(&str, i64)>) -> io::Result<()> {
        let d = &t.entry.document;
        let (name, rounded_by) = rounding.unwrap_or(("none", 0));
        self.text("inv:roundingDocument", name)?;
        self.text("inv:roundingVAT", "none")?;
        if !is_home(t) {
            let vat_from = match t.edition {
                Edition::Czech => "foreignAmount",
                Edition::Slovak => "localAmount",
            };
            self.text("inv:typeCalculateVATForeignCurrency", vat_from)?;
            return self.node("inv:foreignCurrency", |x| {
                x.reference("typ:currency", d.currency.code())?;
                if let Some((rate, per)) = exchange_rate(d) {
                    x.text("typ:rate", &rate)?;
                    x.text("typ:amount", &per.to_string())?;
                }
                x.text("typ:priceSum", &amount(d.totals.gross_minor))
            });
        }
        let sums = |level: Level| {
            d.vat_recap
                .iter()
                .filter(|r| t.vat(Some(r.rate)).level == level)
                .fold((0, 0), |(net, vat), r| {
                    (net + r.net_minor, vat + r.vat_minor)
                })
        };
        let taxed: i64 = d
            .vat_recap
            .iter()
            .filter(|r| r.rate != TaxRate::ZERO)
            .map(|r| r.gross_minor)
            .sum();
        self.node("inv:homeCurrency", |x| {
            let untaxed = d.totals.gross_minor - taxed - rounded_by;
            x.text("typ:priceNone", &amount(untaxed))?;
            for (level, name) in [
                (Level::Low, "typ:priceLow"),
                (Level::High, "typ:priceHigh"),
                (Level::Third, "typ:price3"),
            ] {
                let (net, vat) = sums(level);
                x.text(name, &amount(net))?;
                x.text(&format!("{name}VAT"), &amount(vat))?;
                x.text(&format!("{name}Sum"), &amount(net + vat))?;
            }
            x.node("typ:round", |x| {
                x.text("typ:priceRound", &amount(rounded_by))
            })
        })
    }
}

fn is_home(t: &Taxation) -> bool {
    let home = match t.edition {
        Edition::Czech => Currency::Czk,
        Edition::Slovak => Currency::Eur,
    };
    t.entry.document.currency == home
}

fn currency_node(t: &Taxation) -> &'static str {
    if is_home(t) {
        "inv:homeCurrency"
    } else {
        "inv:foreignCurrency"
    }
}

pub async fn export(
    db: &PgPool,
    tenant_id: Uuid,
    actor: &str,
    period: &PohodaExport,
) -> Result<Vec<u8>, Error> {
    if period.from > period.to {
        return Err(invalid(
            "invalid_period",
            "the period ends before it starts",
        ));
    }
    let mut tx = staff_snapshot(db, tenant_id).await?;
    let count = sqlx::query_scalar!(
        r#"SELECT count(*) AS "n!" FROM invoices WHERE issued_on BETWEEN $1 AND $2"#,
        period.from,
        period.to
    )
    .fetch_one(&mut *tx)
    .await?;
    check_rows(count, MAX_DOCUMENTS, "too_many_invoices")?;
    let entries = sqlx::query!(
        r#"SELECT i.id, i.document, o.ship_to_country,
                  original.taxable_supply_date AS "original_taxed_on?"
           FROM invoices i
           JOIN orders o ON o.id = i.order_id
           LEFT JOIN invoices original ON original.id = i.original_id
           WHERE i.issued_on BETWEEN $1 AND $2
           ORDER BY i.issued_on, i.kind DESC, i.number"#,
        period.from,
        period.to
    )
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|r| {
        Ok(Entry {
            document: serde_json::from_value(r.document)
                .map_err(|e| Error::Internal(format!("stored invoice {}: {e}", r.id)))?,
            ship_to_country: r.ship_to_country,
            original_taxed_on: r.original_taxed_on,
        })
    })
    .collect::<Result<Vec<_>, Error>>()?;
    let rates = sqlx::query!(
        r#"SELECT country, code, (rate * 100)::int AS "rate!", valid_from
           FROM platform.tax_categories"#
    )
    .fetch_all(&mut *tx)
    .await?
    .into_iter()
    .map(|r| {
        Ok(StatutoryRate {
            country: r.country,
            code: r.code,
            rate: TaxRate::from_hundredths(r.rate)?,
            valid_from: r.valid_from,
        })
    })
    .collect::<Result<Vec<_>, Error>>()?;
    let rules = Rules {
        rates,
        distance_sales: tax::require(&mut tx).await?.distance_sales_mode,
    };
    let file = xml(tenant_id, period, &entries, &rules)?;
    audit::record(
        &mut tx,
        actor,
        "invoice.exported",
        "invoice",
        None,
        &json!({ "rows": entries.len(), "from": period.from, "to": period.to }),
    )
    .await?;
    tx.commit().await?;
    Ok(file)
}
