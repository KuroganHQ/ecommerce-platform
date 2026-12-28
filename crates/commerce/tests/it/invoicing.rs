//! Invoice data model (A15, A17): golden files of the structured documents (not PDF bytes) for
//! each scenario, and one PDF render smoke test through the Typst CLI.
//!
//! Regenerate the golden files after an intended change with `UPDATE_GOLDEN=1 cargo test -p
//! commerce --test invoicing` and review the diff.

use chrono::NaiveDate;
use commerce::company::{Company, VatTreatment};
use commerce::invoicing::document::{
    self, BankAccountRef, Customer, Document, EurRate, Issue, OrderSource, OriginalRef,
    PaymentInfo, Rate, Reversed, SourceCharge, SourceLine, Supplier, reverse_units, to_credit,
};
use commerce::money::Currency;
use commerce::pricing::cart::{ChargeKind, ChargePortion};
use commerce::tax::TaxRate;
use uuid::Uuid;

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}

fn rate(r: &str) -> TaxRate {
    r.parse().unwrap()
}

fn cz_supplier() -> Supplier {
    Supplier {
        name: "Demo obchod s.r.o.".into(),
        street: "Dlouhá 12".into(),
        city: "Praha 1".into(),
        postal_code: "110 00".into(),
        country: "CZ".into(),
        company_id: "12345678".into(),
        vat_id: Some("CZ12345678".into()),
        sk_ic_dph: None,
        registry: Some("C 12345 vedená u Městského soudu v Praze".into()),
        email: Some("obchod@example.cz".into()),
        phone: None,
    }
}

fn sk_supplier() -> Supplier {
    Supplier {
        name: "Demo obchod s.r.o.".into(),
        street: "Obchodná 1".into(),
        city: "Bratislava".into(),
        postal_code: "811 06".into(),
        country: "SK".into(),
        company_id: "50123456".into(),
        vat_id: Some("2120123456".into()),
        sk_ic_dph: Some("SK2120123456".into()),
        registry: Some("Obchodný register Mestského súdu Bratislava III, vložka 12345/B".into()),
        email: None,
        phone: None,
    }
}

fn customer(country: &str) -> Customer {
    Customer {
        name: "Jana Nováková".into(),
        company: None,
        street: "Krátká 8".into(),
        city: "Brno".into(),
        postal_code: "602 00".into(),
        country: country.into(),
        email: "jana@example.test".into(),
        buyer_company: None,
    }
}

fn portion(r: &str, gross: i64, vat: i64) -> ChargePortion {
    ChargePortion {
        tax_rate: rate(r),
        gross_minor: gross,
        vat_minor: vat,
        net_minor: gross - vat,
    }
}

/// Two T-shirts (21 %, a 20 CZK coupon share) and a mug (12 %); shipping split across the
/// goods' rates (A15 step 5).
fn cz_order() -> OrderSource {
    OrderSource {
        number: "100001".into(),
        locale: "cs-CZ".into(),
        currency: Currency::Czk,
        vat_payer: true,
        vat_treatment: VatTreatment::Standard,
        vat_country: None,
        lines: vec![
            SourceLine {
                id: id(1),
                name: "Bavlněné tričko".into(),
                options_label: "modrá, M".into(),
                sku: "TEE-BLU-M".into(),
                quantity: 2,
                unit_gross_minor: 12_900,
                total_minor: 23_800,
                tax_rate: rate("21"),
                tax_minor: 4_131,
            },
            SourceLine {
                id: id(2),
                name: "Keramický hrnek".into(),
                options_label: String::new(),
                sku: "MUG-01".into(),
                quantity: 1,
                unit_gross_minor: 24_900,
                total_minor: 24_900,
                tax_rate: rate("12"),
                tax_minor: 2_668,
            },
        ],
        charges: vec![SourceCharge {
            kind: ChargeKind::Shipping,
            name: "Zásilkovna – výdejní místo".into(),
            total_minor: 7_900,
            tax_minor: 1_103,
            portions: vec![portion("21", 3_861, 670), portion("12", 4_039, 433)],
        }],
        customer: customer("CZ"),
    }
}

fn bank() -> Option<BankAccountRef> {
    Some(BankAccountRef {
        iban: "CZ6508000000192000145399".into(),
        bic: Some("GIBACZPX".into()),
        name: "Demo obchod s.r.o.".into(),
    })
}

fn issue(number: &str, duzp: NaiveDate, method: &str, paid: bool, rate: Option<Rate>) -> Issue {
    Issue {
        number: number.into(),
        issued_on: d(2026, 9, 25),
        taxable_supply_date: duzp,
        due_on: d(2026, 9, 25),
        supplier: cz_supplier(),
        payment: PaymentInfo {
            method: method.into(),
            variable_symbol: "100001".into(),
            paid,
            bank_account: bank(),
        },
        rate,
        eur_rate: None,
    }
}

fn golden(name: &str, doc: &Document) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(format!("{name}.json"));
    let actual = serde_json::to_string_pretty(doc).unwrap() + "\n";
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &actual).unwrap();
        return;
    }
    let expected = std::fs::read_to_string(&path)
        .unwrap_or_else(|_| panic!("missing {}: run with UPDATE_GOLDEN=1", path.display()));
    assert_eq!(actual, expected, "golden file {name} differs");
}

fn eur_rate() -> Rate {
    Rate {
        currency: Currency::Eur,
        fixing_date: d(2026, 9, 24),
        amount: 1,
        rate_milli: 24_305,
    }
}

fn assert_consistent(doc: &Document) {
    let sum = |f: fn(&document::DocLine) -> i64| doc.lines.iter().map(f).sum::<i64>();
    assert_eq!(doc.totals.gross_minor, sum(|l| l.gross_minor));
    assert_eq!(doc.totals.vat_minor, sum(|l| l.vat_minor));
    assert_eq!(
        doc.totals.net_minor + doc.totals.vat_minor,
        doc.totals.gross_minor
    );
    let recap_vat: i64 = doc.vat_recap.iter().map(|r| r.vat_minor).sum();
    assert_eq!(recap_vat, doc.totals.vat_minor, "the recap covers all VAT");
}

#[test]
fn prepaid_invoice_is_dated_on_the_payment_and_matches_the_allocations() {
    let src = cz_order();
    let doc = document::invoice(
        &src,
        issue("FV202600001", d(2026, 9, 24), "bank_transfer", true, None),
    );
    assert_consistent(&doc);
    // A15: the invoice is the persisted allocation, never re-priced.
    assert_eq!(doc.totals.gross_minor, 23_800 + 24_900 + 7_900);
    assert_eq!(doc.totals.vat_minor, 4_131 + 2_668 + 1_103);
    assert_eq!(doc.taxable_supply_date, d(2026, 9, 24));
    assert_eq!(doc.vat_recap.len(), 2);
    assert!(doc.czk_recap.is_none());
    golden("invoice-prepaid-czk", &doc);
}

#[test]
fn cod_invoice_is_dated_on_dispatch_with_the_payment_fee() {
    let mut src = cz_order();
    src.charges.push(SourceCharge {
        kind: ChargeKind::PaymentFee,
        name: String::new(),
        total_minor: 3_900,
        tax_minor: 548,
        portions: vec![portion("21", 1_906, 331), portion("12", 1_994, 214)],
    });
    let doc = document::invoice(
        &src,
        issue("FV202600002", d(2026, 9, 25), "cod", false, None),
    );
    assert_consistent(&doc);
    assert!(!doc.payment.paid);
    golden("invoice-cod-czk", &doc);
}

#[test]
fn eur_document_of_a_cz_vat_payer_has_the_czk_recap() {
    let mut src = cz_order();
    src.currency = Currency::Eur;
    src.locale = "sk-SK".into();
    src.customer = customer("SK");
    for l in &mut src.lines {
        l.unit_gross_minor /= 25;
        l.total_minor /= 25;
        l.tax_minor /= 25;
    }
    src.charges[0] = SourceCharge {
        kind: ChargeKind::Shipping,
        name: "Packeta – výdajné miesto".into(),
        total_minor: 290,
        tax_minor: 41,
        portions: vec![portion("21", 142, 25), portion("12", 148, 16)],
    };
    let doc = document::invoice(
        &src,
        issue(
            "FV202600003",
            d(2026, 9, 24),
            "stripe",
            true,
            Some(eur_rate()),
        ),
    );
    assert_consistent(&doc);
    let czk = doc.czk_recap.as_ref().unwrap();
    assert_eq!(czk.rate.rate_milli, 24_305);
    for (eur, czk_row) in doc.vat_recap.iter().zip(&czk.rows) {
        assert_eq!(czk_row.vat_minor, eur_rate().to_czk(eur.vat_minor));
    }
    golden("invoice-eur-czk-recap", &doc);
}

#[test]
fn slovak_supplier_shows_dic_and_ic_dph_and_needs_no_czk_recap() {
    let mut src = cz_order();
    src.currency = Currency::Eur;
    src.locale = "sk".into();
    let mut i = issue(
        "FV202600001",
        d(2026, 9, 24),
        "bank_transfer",
        true,
        Some(eur_rate()),
    );
    i.supplier = sk_supplier();
    let doc = document::invoice(&src, i);
    assert!(doc.czk_recap.is_none(), "only CZ VAT payers recap in CZK");
    assert_eq!(doc.supplier.sk_ic_dph.as_deref(), Some("SK2120123456"));
    golden("invoice-sk-supplier", &doc);
}

fn slovak_issue(number: &str) -> Issue {
    let mut issue = issue(number, d(2026, 9, 25), "stripe", true, None);
    issue.supplier = sk_supplier();
    issue.eur_rate = Some(EurRate {
        currency: Currency::Czk,
        fixing_date: d(2026, 9, 24),
        rate_micro: 24_305_000,
    });
    issue
}

#[test]
fn a_slovak_vat_payers_koruna_document_has_the_vat_in_euros() {
    let doc = document::invoice(&cz_order(), slovak_issue("FV202600010"));
    assert_consistent(&doc);
    let eur = doc.eur_recap.as_ref().unwrap();
    let amounts: Vec<_> = eur
        .rows
        .iter()
        .map(|r| (r.net_minor, r.vat_minor, r.gross_minor))
        .collect();
    assert_eq!(amounts, [(941, 198, 1_139), (1_063, 128, 1_191)]);
    assert_eq!(eur.vat_minor, 326);
    assert!(doc.czk_recap.is_none());
    golden("invoice-czk-eur-recap", &doc);

    let shown = document::render_model(&doc);
    assert_eq!(shown["eur_recap"]["rate"], "24,305");
    assert_eq!(shown["eur_recap"]["rate_date"], "24. 9. 2026");
}

#[test]
fn only_a_slovak_vat_payer_in_another_currency_recaps_in_euros() {
    let recaps = |change: fn(&mut OrderSource, &mut Issue)| {
        let (mut src, mut issue) = (cz_order(), slovak_issue("FV202600010"));
        change(&mut src, &mut issue);
        document::invoice(&src, issue).eur_recap.is_some()
    };
    assert!(recaps(|_, _| {}));
    assert!(recaps(|s, _| s.currency = Currency::Pln));
    assert!(!recaps(|s, _| s.currency = Currency::Eur));
    assert!(!recaps(|s, _| s.vat_payer = false));
    assert!(!recaps(|_, i| i.supplier = cz_supplier()));
}

#[test]
fn partial_credit_notes_add_up_to_the_original_euro_recap() {
    let src = cz_order();
    let inv = document::invoice(&src, slovak_issue("FV202600010"));
    let original = OriginalRef {
        id: id(9),
        number: "FV202600010".into(),
        issued_on: d(2026, 9, 25),
    };
    let mut one_back = src.clone();
    one_back.lines[0].quantity = 1;
    one_back.lines[0].total_minor = 11_900;
    one_back.lines[0].tax_minor = 2_065;
    let mut goods_back = one_back.clone();
    goods_back.lines.clear();
    let mut notes: Vec<Document> = Vec::new();
    for kept in [one_back, goods_back, src.clone().emptied()] {
        let mut note = document::credit_note(
            &kept,
            slovak_issue("DB202600010"),
            to_credit(&inv, &notes, &kept),
            original.clone(),
            None,
        );
        document::settle_eur(&inv, &notes, &mut note);
        notes.push(note);
    }
    let of = |doc: &Document, rate: TaxRate| {
        let rows = &doc.eur_recap.as_ref().unwrap().rows;
        rows.iter()
            .find(|r| r.rate == rate)
            .map_or((0, 0), |r| (r.net_minor, r.vat_minor))
    };
    for rate in [rate("21"), rate("12")] {
        let credited = notes
            .iter()
            .map(|n| of(n, rate))
            .fold((0, 0), |(n, v), r| (n - r.0, v - r.1));
        assert_eq!(credited, of(&inv, rate));
    }
}

fn koruna_order(pieces: &[(i32, i64, i64)]) -> OrderSource {
    let mut src = cz_order();
    let line = src.lines[0].clone();
    src.charges.clear();
    src.lines = (1..)
        .zip(pieces)
        .map(
            |(n, &(quantity, unit_gross_minor, unit_tax_minor))| SourceLine {
                id: id(n),
                quantity,
                unit_gross_minor,
                total_minor: unit_gross_minor * i64::from(quantity),
                tax_rate: rate("23"),
                tax_minor: unit_tax_minor * i64::from(quantity),
                ..line.clone()
            },
        )
        .collect();
    src
}

fn slovak_issue_at(rate_micro: i64) -> Issue {
    let mut issue = slovak_issue("FV202600011");
    issue.eur_rate.as_mut().unwrap().rate_micro = rate_micro;
    issue
}

#[test]
fn only_the_computed_euro_vat_is_rounded_not_its_base() {
    let src = koruna_order(&[(1, 24_900, 4_656)]);
    let doc = document::invoice(&src, slovak_issue_at(25_230_000));
    let eur = doc.eur_recap.unwrap();
    assert_eq!((eur.rows[0].net_minor, eur.vat_minor), (802, 185));
}

#[test]
fn a_credit_note_states_the_euro_vat_less_that_of_what_remains() {
    let inv = document::invoice(
        &koruna_order(&[(3, 24_900, 4_656), (1, 100, 19)]),
        slovak_issue_at(24_308_000),
    );
    let mut notes: Vec<Document> = Vec::new();
    for kept in [
        koruna_order(&[(2, 24_900, 4_656), (1, 100, 19)]),
        koruna_order(&[(1, 24_900, 4_656), (1, 100, 19)]),
        koruna_order(&[(0, 24_900, 4_656), (1, 100, 19)]),
        cz_order().emptied(),
    ] {
        let mut note = document::credit_note(
            &kept,
            slovak_issue_at(24_308_000),
            to_credit(&inv, &notes, &kept),
            OriginalRef {
                id: id(9),
                number: "FV202600011".into(),
                issued_on: d(2026, 9, 25),
            },
            None,
        );
        document::settle_eur(&inv, &notes, &mut note);
        notes.push(note);
    }
    let vat = |doc: &Document| doc.eur_recap.as_ref().unwrap().vat_minor;
    assert_eq!(
        notes.iter().map(vat).collect::<Vec<_>>(),
        [-191, -192, -191, -1]
    );
    assert_eq!(vat(&inv), 575);
}

#[test]
fn non_vat_payer_invoices_without_vat() {
    let mut src = cz_order();
    src.vat_payer = false;
    let doc = document::invoice(
        &src,
        issue(
            "FV202600004",
            d(2026, 9, 24),
            "bank_transfer",
            true,
            Some(eur_rate()),
        ),
    );
    assert!(doc.vat_recap.is_empty() && doc.czk_recap.is_none());
    assert!(
        doc.lines
            .iter()
            .all(|l| l.vat_rate.is_none() && l.vat_minor == 0)
    );
    assert_eq!(doc.totals.gross_minor, doc.totals.net_minor);
    golden("invoice-non-vat-payer", &doc);
}

fn after(src: &OrderSource, gone: Reversed) -> OrderSource {
    let mut kept = src.clone();
    let line = &mut kept.lines[0];
    line.quantity -= gone.quantity;
    line.total_minor -= gone.gross_minor;
    line.tax_minor -= gone.vat_minor;
    kept
}

#[test]
fn partial_credit_note_reverses_the_original_allocations() {
    let src = cz_order();
    let invoice = document::invoice(
        &src,
        issue("FV202600001", d(2026, 9, 24), "bank_transfer", true, None),
    );
    let tee = &src.lines[0];
    // One of the two T-shirts, then the other one and the shipping.
    let (g1, v1) = reverse_units(
        tee.quantity,
        tee.total_minor,
        tee.tax_minor,
        Reversed::default(),
        1,
    );
    assert_eq!((g1, v1), (11_900, 2_066));
    let done = Reversed {
        quantity: 1,
        gross_minor: g1,
        vat_minor: v1,
    };
    let first = document::credit_note(
        &src,
        issue("DB202600001", d(2026, 9, 25), "bank_transfer", true, None),
        to_credit(&invoice, &[], &after(&src, done)),
        OriginalRef {
            id: id(9),
            number: "FV202600001".into(),
            issued_on: d(2026, 9, 24),
        },
        Some("withdrawal".into()),
    );
    assert_consistent(&first);
    assert_eq!(first.totals.gross_minor, -11_900);
    golden("credit-note-partial", &first);

    let (g2, v2) = reverse_units(tee.quantity, tee.total_minor, tee.tax_minor, done, 1);
    // The residual goes to the last unit: both refunds return exactly the allocation.
    assert_eq!((g1 + g2, v1 + v2), (tee.total_minor, tee.tax_minor));
    let mut kept = src.clone();
    kept.lines.remove(0);
    kept.charges.clear();
    let lines = to_credit(&invoice, std::slice::from_ref(&first), &kept);
    let second = document::credit_note(
        &src,
        issue("DB202600002", d(2026, 9, 26), "bank_transfer", true, None),
        lines,
        OriginalRef {
            id: id(9),
            number: "FV202600001".into(),
            issued_on: d(2026, 9, 24),
        },
        None,
    );
    assert_consistent(&second);
    assert_eq!(second.totals.gross_minor, -(g2 + 7_900));
    let both = [first, second];
    assert_eq!(to_credit(&invoice, &both, &kept), []);
    assert_eq!(to_credit(&invoice, &both, &src), []);
}

fn typst() -> commerce::documents::Typst {
    let bin = std::env::var("TYPST_BIN").unwrap_or_else(|_| "typst".into());
    commerce::documents::Typst { bin: bin.into() }
}

#[tokio::test]
async fn every_payment_method_has_its_invoice_and_credit_note() {
    let mut missing = Vec::new();
    for method in commerce::payments::MethodKind::ALL.map(|m| m.as_str()) {
        for locale in ["cs-CZ", "sk-SK", "en"] {
            let mut src = cz_order();
            src.locale = locale.into();
            let paid = |number| issue(number, d(2026, 9, 24), method, true, None);
            let invoice = document::invoice(&src, paid("FV202600001"));
            let original = OriginalRef {
                id: id(9),
                number: "FV202600001".into(),
                issued_on: d(2026, 9, 24),
            };
            let one_piece = Reversed {
                quantity: 1,
                gross_minor: 11_900,
                vat_minor: 2_066,
            };
            let back = to_credit(&invoice, &[], &after(&src, one_piece));
            let credit = document::credit_note(&src, paid("DB202600001"), back, original, None);
            for doc in [invoice, credit] {
                let (kind, data) = (doc.kind, document::render_model(&doc));
                let template = commerce::documents::Template::Invoice;
                match typst().render(template, &data, &[]).await {
                    Ok(pdf) => assert!(pdf.starts_with(b"%PDF-")),
                    Err(e) => missing.push(format!("{method} {locale} {kind:?}: {e}")),
                }
            }
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

/// The one PDF smoke test: the worker's renderer and the invoice template produce a PDF.
/// Needs the Typst CLI (`TYPST_BIN` or `typst` on PATH; CI installs it).
#[tokio::test]
async fn invoice_pdf_renders() {
    let typst = typst();
    for doc in [
        document::invoice(
            &cz_order(),
            issue("FV202600001", d(2026, 9, 24), "bank_transfer", true, None),
        ),
        document::invoice(
            &exempt_order(),
            issue(
                "FV202600005",
                d(2026, 9, 25),
                "stripe",
                true,
                Some(eur_rate()),
            ),
        ),
        document::invoice(&cz_order(), slovak_issue("FV202600010")),
    ] {
        let pdf = typst
            .render(
                commerce::documents::Template::Invoice,
                &document::render_model(&doc),
                &[],
            )
            .await
            .expect("typst renders the invoice (is the Typst CLI installed?)");
        assert!(pdf.starts_with(b"%PDF-"), "not a PDF");
        assert!(pdf.len() > 5_000);
    }
}

#[test]
fn partial_credit_notes_add_up_to_the_original_czk_recap() {
    let mut src = cz_order();
    src.currency = Currency::Eur;
    src.charges.clear();
    src.lines = vec![SourceLine {
        id: id(7),
        name: "Odznak".into(),
        options_label: String::new(),
        sku: "PIN".into(),
        quantity: 2,
        unit_gross_minor: 6,
        total_minor: 12,
        tax_rate: rate("21"),
        tax_minor: 2,
    }];
    let inv = document::invoice(
        &src,
        issue(
            "FV202600009",
            d(2026, 9, 24),
            "stripe",
            true,
            Some(eur_rate()),
        ),
    );
    let orig = inv.czk_recap.clone().unwrap();
    // €0.02 VAT × 24.305 = CZK 0.4861 → 0.49; each €0.01 alone → 0.24.
    assert_eq!(orig.rows[0].vat_minor, 49);
    let original = OriginalRef {
        id: id(9),
        number: "FV202600009".into(),
        issued_on: d(2026, 9, 24),
    };
    let note = |n: &str, done: Reversed, prior: &[Document]| {
        let (g, v) = reverse_units(2, 12, 2, done, 1);
        let gone = Reversed {
            quantity: done.quantity + 1,
            gross_minor: done.gross_minor + g,
            vat_minor: done.vat_minor + v,
        };
        let mut cn = document::credit_note(
            &src,
            issue(n, d(2026, 9, 25), "stripe", true, Some(eur_rate())),
            to_credit(&inv, prior, &after(&src, gone)),
            original.clone(),
            None,
        );
        let mut czk = cn.czk_recap.clone().unwrap();
        document::settle_czk_residual(&inv, &orig, prior, &cn.vat_recap, &mut czk);
        cn.czk_recap = Some(czk);
        (cn, g, v)
    };
    let (first, g1, v1) = note("DB202600001", Reversed::default(), &[]);
    let done = Reversed {
        quantity: 1,
        gross_minor: g1,
        vat_minor: v1,
    };
    let (second, _, _) = note("DB202600002", done, std::slice::from_ref(&first));
    let czk = |d: &Document| d.czk_recap.as_ref().unwrap().rows[0].clone();
    assert_eq!(-(czk(&first).vat_minor + czk(&second).vat_minor), 49);
    assert_eq!(
        -(czk(&first).net_minor + czk(&second).net_minor),
        orig.rows[0].net_minor
    );
}

fn slovak_company() -> Company {
    Company {
        country: "SK".into(),
        name: "Vzor s.r.o.".into(),
        registration_number: Some("50123456".into()),
        tax_number: Some("2120123456".into()),
        vat_number: Some("SK2120123456".into()),
    }
}

fn exempt_order() -> OrderSource {
    OrderSource {
        vat_treatment: VatTreatment::IntraEuExempt,
        currency: Currency::Eur,
        locale: "sk-SK".into(),
        lines: vec![SourceLine {
            quantity: 3,
            unit_gross_minor: 423,
            total_minor: 1_268,
            tax_rate: TaxRate::ZERO,
            tax_minor: 0,
            ..cz_order().lines[0].clone()
        }],
        charges: vec![SourceCharge {
            kind: ChargeKind::Shipping,
            name: "PPL".into(),
            total_minor: 317,
            tax_minor: 0,
            portions: vec![portion("0", 317, 0)],
        }],
        customer: Customer {
            company: Some("Vzor s.r.o.".into()),
            buyer_company: Some(slovak_company()),
            ..customer("SK")
        },
        ..cz_order()
    }
}

#[test]
fn an_exempt_invoice_and_its_credit_note_name_the_exemption_and_both_vat_numbers() {
    let src = exempt_order();
    let invoice = document::invoice(
        &src,
        issue(
            "FV202600005",
            d(2026, 9, 25),
            "stripe",
            true,
            Some(eur_rate()),
        ),
    );
    assert_consistent(&invoice);
    assert_eq!(invoice.totals.gross_minor, 1_585);
    assert_eq!(invoice.totals.vat_minor, 0);
    golden("invoice-intra-eu-exempt", &invoice);

    let line = &src.lines[0];
    let (gross, vat) = reverse_units(3, line.total_minor, 0, Reversed::default(), 1);
    let gone = Reversed {
        quantity: 1,
        gross_minor: gross,
        vat_minor: vat,
    };
    let note = document::credit_note(
        &src,
        issue(
            "DB202600005",
            d(2026, 9, 26),
            "stripe",
            true,
            Some(eur_rate()),
        ),
        to_credit(&invoice, &[], &after(&src, gone)),
        OriginalRef {
            id: id(9),
            number: "FV202600005".into(),
            issued_on: d(2026, 9, 25),
        },
        None,
    );
    assert_consistent(&note);
    for doc in [&invoice, &note] {
        let printed = document::render_model(doc);
        assert_eq!(printed["supplier"]["vat_id"], "CZ12345678");
        assert_eq!(printed["customer"]["name"], "Vzor s.r.o.");
        assert_eq!(
            printed["customer"]["numbers"],
            serde_json::json!([
                ["IČO", "50123456"],
                ["DIČ", "2120123456"],
                ["IČ DPH", "SK2120123456"]
            ])
        );
        assert_eq!(
            printed["exemption"],
            "Dodanie je oslobodené od dane – dodanie tovaru do iného členského štátu \
             (§ 64 českého zákona č. 235/2004 Sb., čl. 138 smernice Rady 2006/112/ES)."
        );
        assert_eq!(printed["lines"][0]["vat_rate"], "oslobodené");
        assert_eq!(printed["vat_recap"][0]["rate"], "oslobodené");
    }
}

#[test]
fn a_domestic_company_invoice_has_the_numbers_and_the_vat() {
    let mut src = cz_order();
    src.customer.buyer_company = Some(Company {
        country: "CZ".into(),
        name: "Příklad a.s.".into(),
        registration_number: Some("87654321".into()),
        tax_number: None,
        vat_number: Some("CZ87654321".into()),
    });
    let doc = document::invoice(
        &src,
        issue("FV202600006", d(2026, 9, 24), "bank_transfer", true, None),
    );
    let printed = document::render_model(&doc);
    assert_eq!(printed["customer"]["name"], "Příklad a.s.");
    assert_eq!(printed["customer"]["address"][0], "Jana Nováková");
    assert_eq!(
        printed["customer"]["numbers"],
        serde_json::json!([["IČO", "87654321"], ["DIČ", "CZ87654321"]])
    );
    assert_eq!(printed["exemption"], serde_json::Value::Null);
    assert_eq!(doc.totals.vat_minor, 4_131 + 2_668 + 1_103);
}

#[test]
fn a_document_stored_before_company_purchases_still_loads() {
    let stored = include_str!("../golden/invoice-prepaid-czk.json");
    let doc: Document = serde_json::from_str(stored).unwrap();
    assert_eq!(doc.vat_treatment, VatTreatment::Standard);
    assert_eq!(doc.customer.buyer_company, None);
}
