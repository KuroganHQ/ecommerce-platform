use chrono::NaiveDate;
use commerce::company::{Company, VatTreatment};
use commerce::invoicing::document::{
    self, Customer, DocLine, Document, EurRate, Issue, OrderSource, OriginalRef, PaymentInfo,
    SourceCharge, SourceLine, Supplier, to_credit,
};
use commerce::invoicing::ubl::{self, Missing};
use commerce::money::Currency;
use commerce::pricing::cart::{ChargeKind, ChargePortion};
use commerce::tax::{TaxRate, vat_from_gross};
use uuid::Uuid;

fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, 1, d).unwrap()
}

fn line(n: u128, name: &str, rate: &str, quantity: i32, unit: i64, total: i64) -> SourceLine {
    let tax_rate: TaxRate = rate.parse().unwrap();
    SourceLine {
        id: Uuid::from_u128(n),
        name: name.into(),
        options_label: String::new(),
        sku: format!("SKU-{n}"),
        quantity,
        unit_gross_minor: unit,
        total_minor: total,
        tax_rate,
        tax_minor: vat_from_gross(total, tax_rate),
    }
}

fn charge(kind: ChargeKind, name: &str, portions: &[(&str, i64)]) -> SourceCharge {
    let portions: Vec<ChargePortion> = portions
        .iter()
        .map(|(rate, gross)| {
            let tax_rate: TaxRate = rate.parse().unwrap();
            let vat_minor = vat_from_gross(*gross, tax_rate);
            ChargePortion {
                tax_rate,
                gross_minor: *gross,
                vat_minor,
                net_minor: gross - vat_minor,
            }
        })
        .collect();
    SourceCharge {
        kind,
        name: name.into(),
        total_minor: portions.iter().map(|p| p.gross_minor).sum(),
        tax_minor: portions.iter().map(|p| p.vat_minor).sum(),
        portions,
    }
}

fn order() -> OrderSource {
    OrderSource {
        number: "100001".into(),
        locale: "sk-SK".into(),
        currency: Currency::Eur,
        vat_payer: true,
        vat_treatment: VatTreatment::Standard,
        vat_country: None,
        lines: vec![
            line(1, "Tričko \"Basic\" <M> & ponožky", "23", 3, 1_290, 3_333),
            line(2, "Minerálna voda", "19", 7, 89, 623),
            line(3, "Kniha", "5", 1, 1_499, 1_499),
        ],
        charges: vec![charge(
            ChargeKind::Shipping,
            "Kuriér",
            &[("23", 239), ("19", 45), ("5", 107)],
        )],
        customer: Customer {
            name: "Eva Kováčová".into(),
            company: Some("Vzor s.r.o.".into()),
            street: "Hlavná 1".into(),
            city: "Košice".into(),
            postal_code: "040 01".into(),
            country: "SK".into(),
            email: "eva@example.test".into(),
            buyer_company: Some(Company {
                country: "SK".into(),
                name: "Vzor s.r.o.".into(),
                registration_number: Some("50123456".into()),
                tax_number: Some("2120123456".into()),
                vat_number: Some("SK2120123456".into()),
            }),
        },
    }
}

fn issue(number: &str, method: &str, paid: bool) -> Issue {
    Issue {
        number: number.into(),
        issued_on: day(5),
        taxable_supply_date: day(4),
        due_on: day(5),
        supplier: Supplier {
            name: "Obchod & syn s.r.o.".into(),
            street: "Obchodná 1".into(),
            city: "Bratislava".into(),
            postal_code: "811 06".into(),
            country: "SK".into(),
            company_id: "36 123 456".into(),
            vat_id: Some("2020999999".into()),
            sk_ic_dph: Some("SK2020999999".into()),
            registry: None,
            email: None,
            phone: None,
        },
        payment: PaymentInfo {
            method: method.into(),
            variable_symbol: "100001".into(),
            paid,
            bank_account: None,
        },
        rate: None,
        eur_rate: None,
    }
}

fn prepaid() -> Document {
    document::invoice(&order(), issue("FV202700001", "stripe", true))
}

fn cash_on_delivery(rounding: SourceCharge) -> Document {
    let mut src = order();
    src.charges
        .push(charge(ChargeKind::PaymentFee, "", &[("23", 150)]));
    src.charges.push(rounding);
    if let Some(company) = &mut src.customer.buyer_company {
        company.vat_number = None;
    }
    document::invoice(&src, issue("FV202700002", "cod", false))
}

fn credit_note(lines: Vec<DocLine>) -> Document {
    document::credit_note(
        &order(),
        issue("DB202700001", "stripe", true),
        lines,
        OriginalRef {
            id: Uuid::from_u128(9),
            number: "FV202700001".into(),
            issued_on: day(2),
        },
        None,
    )
}

fn euros(minor: i64) -> String {
    format!("{}.{:02}", minor / 100, minor % 100)
}

fn has_the_document_totals_and_matches_golden(name: &str, doc: &Document) {
    let xml = String::from_utf8(ubl::xml(doc).unwrap()).unwrap();
    let currency = doc.currency;
    let printed = |v: i64| euros(v.abs());
    let vat = printed(doc.totals.vat_minor);
    assert!(xml.contains(&format!("<cbc:TaxAmount currencyID=\"{currency}\">{vat}<")));
    let total = if doc.payment.paid {
        "PrepaidAmount"
    } else {
        "PayableAmount"
    };
    let gross = printed(doc.totals.gross_minor);
    assert!(xml.contains(&format!("<cbc:{total} currencyID=\"{currency}\">{gross}<")));

    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("e-invoice-{name}.xml"));
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::write(&path, &xml).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing {}: run with UPDATE_GOLDEN=1", path.display()));
    assert_eq!(xml, expected, "golden file {name} differs");
}

#[test]
fn a_prepaid_order() {
    has_the_document_totals_and_matches_golden("prepaid", &prepaid());
}

#[test]
fn cash_on_delivery_with_a_fee_and_rounding() {
    let outside_vat = SourceCharge {
        portions: vec![],
        ..charge(ChargeKind::Rounding, "", &[("0", 4)])
    };
    has_the_document_totals_and_matches_golden("cod", &cash_on_delivery(outside_vat));
    let in_vat_base = charge(ChargeKind::Rounding, "", &[("23", -1)]);
    let mut down = in_vat_base.clone();
    down.total_minor = -21;
    down.portions = charge(ChargeKind::Rounding, "", &[("23", -21)]).portions;
    down.tax_minor = down.portions[0].vat_minor;
    has_the_document_totals_and_matches_golden("cod-taxed-rounding", &cash_on_delivery(down));
}

#[test]
fn a_partial_refund() {
    let src = order();
    let gross = 1_111;
    let vat = vat_from_gross(gross, src.lines[0].tax_rate);
    let mut kept = src.clone();
    kept.lines[0].quantity -= 1;
    kept.lines[0].total_minor -= gross;
    kept.lines[0].tax_minor -= vat;
    let lines = to_credit(&prepaid(), &[], &kept);
    has_the_document_totals_and_matches_golden("credit-note", &credit_note(lines));
}

#[test]
fn a_refund_of_the_shipping_alone() {
    let mut kept = order();
    kept.charges.clear();
    let lines = to_credit(&prepaid(), &[], &kept);
    has_the_document_totals_and_matches_golden("credit-note-shipping", &credit_note(lines));
}

#[test]
fn only_a_domestic_sale_of_a_slovak_vat_payer_to_a_slovak_company_needs_one() {
    let case = |ship_to: &str, change: fn(&mut Document)| {
        let mut doc = prepaid();
        change(&mut doc);
        ubl::needed(&doc, ship_to)
    };
    assert!(case("SK", |_| {}));
    assert!(case("SK", |d| d.payment.method = "cod".into()));
    let not_needed: [(&str, bool); 6] = [
        (
            "private buyer",
            case("SK", |d| d.customer.buyer_company = None),
        ),
        ("goods leave Slovakia", case("CZ", |_| {})),
        (
            "seller is not a VAT payer",
            case("SK", |d| d.vat_payer = false),
        ),
        (
            "Czech seller",
            case("SK", |d| d.supplier.country = "CZ".into()),
        ),
        (
            "Czech company",
            case("SK", |d| {
                if let Some(c) = &mut d.customer.buyer_company {
                    c.country = "CZ".into();
                }
            }),
        ),
        (
            "exempt supply to another EU country",
            case("SK", |d| d.vat_treatment = VatTreatment::IntraEuExempt),
        ),
    ];
    for (name, needed) in not_needed {
        assert!(!needed, "{name}");
    }
}

#[test]
fn what_is_missing_is_named_and_no_file_is_made() {
    let mut doc = prepaid();
    assert_eq!(ubl::missing(&doc), vec![]);
    doc.supplier.company_id = "n/a".into();
    doc.supplier.vat_id = None;
    doc.supplier.sk_ic_dph = None;
    doc.supplier.postal_code = " ".into();
    doc.customer.buyer_company = None;
    doc.customer.street = String::new();
    let mut missing = ubl::missing(&doc);
    missing.sort_by_key(|m| *m as u8);
    assert_eq!(
        missing,
        vec![
            Missing::SupplierCompanyId,
            Missing::SupplierTaxId,
            Missing::SupplierVatId,
            Missing::SupplierAddress,
            Missing::CustomerCompanyId,
            Missing::CustomerTaxId,
            Missing::CustomerAddress,
        ]
    );
    assert_eq!(ubl::xml(&doc).unwrap_err().code(), "e_invoice_incomplete");
}

fn in_koruna(doc: impl FnOnce(&OrderSource, Issue) -> Document) -> Document {
    let mut src = order();
    src.currency = Currency::Czk;
    let mut issue = issue("FV202700003", "stripe", true);
    issue.eur_rate = Some(EurRate {
        currency: Currency::Czk,
        fixing_date: day(1),
        rate_micro: 24_493_000,
    });
    doc(&src, issue)
}

fn states_the_vat_in_euros(doc: &Document) {
    let xml = String::from_utf8(ubl::xml(doc).unwrap()).unwrap();
    let vat = euros(doc.eur_recap.as_ref().unwrap().vat_minor.abs());
    assert!(xml.contains("<cbc:TaxCurrencyCode>EUR</cbc:TaxCurrencyCode>"));
    assert_eq!(xml.matches("currencyID=\"EUR\"").count(), 1);
    assert!(xml.contains(&format!("<cbc:TaxAmount currencyID=\"EUR\">{vat}<")));
}

#[test]
fn a_sale_in_another_currency_states_the_vat_in_euros_too() {
    let invoice = in_koruna(document::invoice);
    assert_eq!(ubl::missing(&invoice), vec![]);
    states_the_vat_in_euros(&invoice);
    has_the_document_totals_and_matches_golden("czk", &invoice);

    let mut kept = order();
    kept.charges.clear();
    let lines = to_credit(&invoice, &[], &kept);
    let original = OriginalRef {
        id: Uuid::from_u128(9),
        number: "FV202700003".into(),
        issued_on: day(2),
    };
    let note = in_koruna(|src, issue| document::credit_note(src, issue, lines, original, None));
    states_the_vat_in_euros(&note);
    has_the_document_totals_and_matches_golden("credit-note-czk", &note);
}

#[test]
fn an_older_document_in_another_currency_lacks_the_vat_in_euros() {
    let mut src = order();
    src.currency = Currency::Czk;
    let doc = document::invoice(&src, issue("FV202700003", "stripe", true));
    assert!(ubl::needed(&doc, "SK"));
    assert_eq!(
        serde_json::to_value(ubl::missing(&doc)).unwrap(),
        serde_json::json!(["vat_in_euros"])
    );
    assert_eq!(ubl::xml(&doc).unwrap_err().code(), "e_invoice_incomplete");
}
