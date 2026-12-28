use std::io;

use chrono::NaiveDate;
use platform::Error;
use quick_xml::events::{BytesDecl, BytesEnd, BytesStart, BytesText, Event};
use quick_xml::writer::Writer;
use serde::Serialize;
use utoipa::ToSchema;

use super::document::{DocLine, Document, DocumentKind, LineKind};
use crate::company::{VatTreatment, compact, digits};
use crate::money::{Currency, div_round_half_up};
use crate::tax::TaxRate;

/// Whether the act requires an e-invoice (§ 85o(2) and (3) of Slovak Act No. 222/2004): a
/// Slovak VAT payer sells goods that stay in Slovakia to a company established there. A credit
/// note needs one when the invoice it corrects does.
pub fn needed(invoice: &Document, ship_to_country: &str) -> bool {
    let buyer = invoice.customer.buyer_company.as_ref();
    invoice.vat_payer
        && invoice.vat_treatment == VatTreatment::Standard
        && invoice.supplier.country == "SK"
        && ship_to_country == "SK"
        && buyer.is_some_and(|c| c.country == "SK")
}

/// What the file needs and the document lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Missing {
    SupplierCompanyId,
    SupplierTaxId,
    SupplierVatId,
    SupplierAddress,
    CustomerCompanyId,
    CustomerTaxId,
    CustomerAddress,
    /// § 74(1)(i) of the act; an older document in another currency does not state it.
    VatInEuros,
}

const COMMERCIAL_INVOICE: &str = "380";
const INVOICE_FOR_A_PAYMENT_RECEIVED: &str = "388";
const CREDIT_NOTE: &str = "381";
const MONEY_PLACES: usize = 2;
const UNIT_PRICE_PLACES: usize = 6;

struct Party<'a> {
    name: &'a str,
    street: &'a str,
    city: &'a str,
    postal_code: &'a str,
    ico: String,
    dic: String,
    ic_dph: Option<String>,
}

fn parties(d: &Document) -> Result<(Party<'_>, Party<'_>), Vec<Missing>> {
    let mut missing = Vec::new();
    let mut number = |value: Option<&str>, length: usize, field: Missing| {
        let value = compact(value).filter(|v| digits(v, length, length));
        value.unwrap_or_else(|| {
            missing.push(field);
            String::new()
        })
    };
    let (s, c) = (&d.supplier, &d.customer);
    let buyer = c.buyer_company.as_ref();
    let supplier = Party {
        name: &s.name,
        street: &s.street,
        city: &s.city,
        postal_code: &s.postal_code,
        ico: number(Some(&s.company_id), 8, Missing::SupplierCompanyId),
        dic: number(s.vat_id.as_deref(), 10, Missing::SupplierTaxId),
        ic_dph: s.sk_ic_dph.clone(),
    };
    let customer = Party {
        name: buyer.map_or(&c.name, |b| &b.name),
        street: &c.street,
        city: &c.city,
        postal_code: &c.postal_code,
        ico: number(
            buyer.and_then(|b| b.registration_number.as_deref()),
            8,
            Missing::CustomerCompanyId,
        ),
        dic: number(
            buyer.and_then(|b| b.tax_number.as_deref()),
            10,
            Missing::CustomerTaxId,
        ),
        ic_dph: buyer.and_then(|b| b.vat_number.clone()),
    };
    if supplier.ic_dph.is_none() {
        missing.push(Missing::SupplierVatId);
    }
    for (party, field) in [
        (&supplier, Missing::SupplierAddress),
        (&customer, Missing::CustomerAddress),
    ] {
        if [party.street, party.city, party.postal_code]
            .iter()
            .any(|v| v.trim().is_empty())
        {
            missing.push(field);
        }
    }
    if d.currency != Currency::Eur && d.eur_recap.is_none() {
        missing.push(Missing::VatInEuros);
    }
    if missing.is_empty() {
        Ok((supplier, customer))
    } else {
        Err(missing)
    }
}

pub fn missing(d: &Document) -> Vec<Missing> {
    parties(d).err().unwrap_or_default()
}

/// The file. `409 e_invoice_incomplete` when the document lacks something it needs.
pub fn xml(d: &Document) -> Result<Vec<u8>, Error> {
    let (supplier, customer) = parties(d).map_err(|missing| Error::Conflict {
        code: "e_invoice_incomplete",
        detail: format!("the document lacks: {missing:?}"),
    })?;
    let mut x = Xml {
        w: Writer::new_with_indent(Vec::new(), b' ', 2),
        currency: d.currency.code(),
        sign: match d.kind {
            DocumentKind::Invoice => 1,
            DocumentKind::CreditNote => -1,
        },
    };
    x.document(d, &supplier, &customer)
        .map_err(|e| Error::Internal(format!("e-invoice {}: {e}", d.number)))?;
    Ok(x.w.into_inner())
}

struct Xml {
    w: Writer<Vec<u8>>,
    currency: &'static str,
    /// Credit notes are stored negative; UBL states them positive.
    sign: i64,
}

fn lines_in_vat_base(d: &Document) -> impl Iterator<Item = (&DocLine, TaxRate)> {
    d.lines
        .iter()
        .filter_map(|l| l.vat_rate.map(|rate| (l, rate)))
}

fn decimal(value: i128, places: usize) -> String {
    let digits = format!("{:0>width$}", value.abs(), width = places + 1);
    let (units, fraction) = digits.split_at(digits.len() - places);
    format!("{}{units}.{fraction}", if value < 0 { "-" } else { "" })
}

impl Xml {
    fn node(
        &mut self,
        name: &str,
        children: impl FnOnce(&mut Self) -> io::Result<()>,
    ) -> io::Result<()> {
        self.w.write_event(Event::Start(BytesStart::new(name)))?;
        children(self)?;
        self.w.write_event(Event::End(BytesEnd::new(name)))
    }

    fn text(&mut self, name: &str, value: &str) -> io::Result<()> {
        self.text_with(name, None, value)
    }

    fn text_with(
        &mut self,
        name: &str,
        attribute: Option<(&str, &str)>,
        value: &str,
    ) -> io::Result<()> {
        let printable: String = value.chars().filter(|c| !c.is_control()).collect();
        self.w
            .create_element(name)
            .with_attributes(attribute)
            .write_text_content(BytesText::new(&printable))?;
        Ok(())
    }

    fn amount(&mut self, name: &str, minor: i64) -> io::Result<()> {
        let value = decimal(i128::from(self.sign * minor), MONEY_PLACES);
        self.text_with(name, Some(("currencyID", self.currency)), &value)
    }

    fn date(&mut self, name: &str, date: NaiveDate) -> io::Result<()> {
        self.text(name, &date.to_string())
    }

    fn vat_scheme(&mut self) -> io::Result<()> {
        self.node("cac:TaxScheme", |x| x.text("cbc:ID", "VAT"))
    }

    fn vat_category(&mut self, name: &str, rate: TaxRate) -> io::Result<()> {
        self.node(name, |x| {
            x.text("cbc:ID", "S")?;
            x.text("cbc:Percent", &rate.to_string())?;
            x.vat_scheme()
        })
    }

    fn document(&mut self, d: &Document, seller: &Party, buyer: &Party) -> io::Result<()> {
        let credit = d.kind == DocumentKind::CreditNote;
        let root = if credit { "CreditNote" } else { "Invoice" };
        self.w
            .write_event(Event::Decl(BytesDecl::new("1.0", Some("UTF-8"), None)))?;
        let namespace = format!("urn:oasis:names:specification:ubl:schema:xsd:{root}-2");
        let start = BytesStart::new(root).with_attributes([
            ("xmlns", namespace.as_str()),
            (
                "xmlns:cac",
                "urn:oasis:names:specification:ubl:schema:xsd:CommonAggregateComponents-2",
            ),
            (
                "xmlns:cbc",
                "urn:oasis:names:specification:ubl:schema:xsd:CommonBasicComponents-2",
            ),
        ]);
        self.w.write_event(Event::Start(start))?;
        self.header(d, credit)?;
        self.party("cac:AccountingSupplierParty", seller)?;
        self.party("cac:AccountingCustomerParty", buyer)?;
        self.amounts(d, credit)?;
        self.w.write_event(Event::End(BytesEnd::new(root)))
    }

    fn header(&mut self, d: &Document, credit: bool) -> io::Result<()> {
        self.text(
            "cbc:CustomizationID",
            "urn:cen.eu:en16931:2017#compliant#urn:fdc:peppol.eu:2017:poacc:billing:3.0",
        )?;
        self.text(
            "cbc:ProfileID",
            "urn:fdc:peppol.eu:2017:poacc:billing:01:1.0",
        )?;
        self.text("cbc:ID", &d.number)?;
        self.date("cbc:IssueDate", d.issued_on)?;
        let tax_point = Some(d.taxable_supply_date).filter(|t| *t != d.issued_on);
        if credit {
            if let Some(date) = tax_point {
                self.date("cbc:TaxPointDate", date)?;
            }
            self.text("cbc:CreditNoteTypeCode", CREDIT_NOTE)?;
        } else {
            self.date("cbc:DueDate", d.due_on)?;
            let issued_at_dispatch = d.payment.method == "cod";
            let kind = if issued_at_dispatch {
                COMMERCIAL_INVOICE
            } else {
                INVOICE_FOR_A_PAYMENT_RECEIVED
            };
            self.text("cbc:InvoiceTypeCode", kind)?;
            if let Some(date) = tax_point {
                self.date("cbc:TaxPointDate", date)?;
            }
        }
        self.text("cbc:DocumentCurrencyCode", d.currency.code())?;
        if d.eur_recap.is_some() {
            self.text("cbc:TaxCurrencyCode", Currency::Eur.code())?;
        }
        self.node("cac:OrderReference", |x| x.text("cbc:ID", &d.order_number))?;
        if let Some(original) = &d.original {
            self.node("cac:BillingReference", |x| {
                x.node("cac:InvoiceDocumentReference", |x| {
                    x.text("cbc:ID", &original.number)?;
                    x.date("cbc:IssueDate", original.issued_on)
                })
            })?;
        }
        Ok(())
    }

    fn party(&mut self, role: &str, p: &Party) -> io::Result<()> {
        self.node(role, |x| {
            x.node("cac:Party", |x| {
                x.text_with("cbc:EndpointID", Some(("schemeID", "0245")), &p.dic)?;
                x.node("cac:PostalAddress", |x| {
                    x.text("cbc:StreetName", p.street)?;
                    x.text("cbc:CityName", p.city)?;
                    x.text("cbc:PostalZone", p.postal_code)?;
                    x.node("cac:Country", |x| x.text("cbc:IdentificationCode", "SK"))
                })?;
                if let Some(ic_dph) = &p.ic_dph {
                    x.node("cac:PartyTaxScheme", |x| {
                        x.text("cbc:CompanyID", ic_dph)?;
                        x.vat_scheme()
                    })?;
                }
                x.node("cac:PartyLegalEntity", |x| {
                    x.text("cbc:RegistrationName", p.name)?;
                    x.text_with("cbc:CompanyID", Some(("schemeID", "0158")), &p.ico)
                })
            })
        })
    }

    fn amounts(&mut self, d: &Document, credit: bool) -> io::Result<()> {
        let (mut lines, mut charges): (Vec<_>, Vec<_>) =
            lines_in_vat_base(d).partition(|(l, _)| l.kind == LineKind::Goods);
        if lines.is_empty() {
            // UBL needs a line, and a credit note can refund only the shipping.
            std::mem::swap(&mut lines, &mut charges);
        }
        for (line, rate) in &charges {
            self.charge(line, *rate)?;
        }
        self.node("cac:TaxTotal", |x| {
            x.amount("cbc:TaxAmount", d.totals.vat_minor)?;
            for row in &d.vat_recap {
                x.node("cac:TaxSubtotal", |x| {
                    x.amount("cbc:TaxableAmount", row.net_minor)?;
                    x.amount("cbc:TaxAmount", row.vat_minor)?;
                    x.vat_category("cac:TaxCategory", row.rate)
                })?;
            }
            Ok(())
        })?;
        if let Some(eur) = &d.eur_recap {
            let vat = decimal(i128::from(self.sign * eur.vat_minor), MONEY_PLACES);
            let currency = Some(("currencyID", Currency::Eur.code()));
            self.node("cac:TaxTotal", |x| {
                x.text_with("cbc:TaxAmount", currency, &vat)
            })?;
        }
        self.totals(d, &lines, &charges)?;
        for (i, (line, rate)) in lines.iter().enumerate() {
            self.line(i + 1, line, *rate, credit)?;
        }
        Ok(())
    }

    fn is_charge(&self, l: &DocLine) -> bool {
        self.sign * l.net_minor >= 0
    }

    fn charge(&mut self, l: &DocLine, rate: TaxRate) -> io::Result<()> {
        let is_charge = self.is_charge(l);
        let code = match l.kind {
            LineKind::Shipping => Some("FC"),
            LineKind::PaymentFee => Some("AEK"),
            LineKind::Goods | LineKind::Rounding => None,
        };
        self.node("cac:AllowanceCharge", |x| {
            x.text(
                "cbc:ChargeIndicator",
                if is_charge { "true" } else { "false" },
            )?;
            if let Some(code) = code {
                x.text("cbc:AllowanceChargeReasonCode", code)?;
            }
            x.text("cbc:AllowanceChargeReason", &l.name)?;
            x.amount(
                "cbc:Amount",
                if is_charge { l.net_minor } else { -l.net_minor },
            )?;
            x.vat_category("cac:TaxCategory", rate)
        })
    }

    fn totals(
        &mut self,
        d: &Document,
        lines: &[(&DocLine, TaxRate)],
        charges: &[(&DocLine, TaxRate)],
    ) -> io::Result<()> {
        let net = |lines: &[(&DocLine, TaxRate)]| lines.iter().map(|(l, _)| l.net_minor).sum();
        let (added, taken): (Vec<_>, Vec<_>) = charges.iter().partition(|(l, _)| self.is_charge(l));
        let (exclusive, vat): (i64, i64) = d
            .vat_recap
            .iter()
            .fold((0, 0), |(n, v), r| (n + r.net_minor, v + r.vat_minor));
        let gross = d.totals.gross_minor;
        let prepaid = if d.payment.paid { gross } else { 0 };
        self.node("cac:LegalMonetaryTotal", |x| {
            x.amount("cbc:LineExtensionAmount", net(lines))?;
            x.amount("cbc:TaxExclusiveAmount", exclusive)?;
            x.amount("cbc:TaxInclusiveAmount", exclusive + vat)?;
            x.amount("cbc:AllowanceTotalAmount", -net(&taken))?;
            x.amount("cbc:ChargeTotalAmount", net(&added))?;
            x.amount("cbc:PrepaidAmount", prepaid)?;
            x.amount("cbc:PayableRoundingAmount", gross - exclusive - vat)?;
            x.amount("cbc:PayableAmount", gross - prepaid)
        })
    }

    fn line(&mut self, number: usize, l: &DocLine, rate: TaxRate, credit: bool) -> io::Result<()> {
        let (name, quantity) = if credit {
            ("cac:CreditNoteLine", "cbc:CreditedQuantity")
        } else {
            ("cac:InvoiceLine", "cbc:InvoicedQuantity")
        };
        let net_unit_price = div_round_half_up(
            i128::from(self.sign * l.net_minor)
                * 10_i128.pow((UNIT_PRICE_PLACES - MONEY_PLACES) as u32),
            i128::from(l.quantity.max(1)),
        );
        self.node(name, |x| {
            x.text("cbc:ID", &number.to_string())?;
            x.text_with(quantity, Some(("unitCode", "H87")), &l.quantity.to_string())?;
            x.amount("cbc:LineExtensionAmount", l.net_minor)?;
            x.node("cac:Item", |x| {
                x.text("cbc:Name", &l.name)?;
                if let Some(sku) = l.sku.as_deref().filter(|s| !s.is_empty()) {
                    x.node("cac:SellersItemIdentification", |x| x.text("cbc:ID", sku))?;
                }
                x.vat_category("cac:ClassifiedTaxCategory", rate)
            })?;
            x.node("cac:Price", |x| {
                let currency = x.currency;
                x.text_with(
                    "cbc:PriceAmount",
                    Some(("currencyID", currency)),
                    &decimal(net_unit_price, UNIT_PRICE_PLACES),
                )
            })
        })
    }
}
