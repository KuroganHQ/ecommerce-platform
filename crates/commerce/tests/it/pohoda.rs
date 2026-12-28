use chrono::NaiveDate;
use commerce::company::{Company, VatTreatment};
use commerce::invoicing::document::{
    self, Customer, Document, EurRate, Issue, LineKind, OrderSource, OriginalRef, PaymentInfo,
    Rate, Reversed, SourceCharge, SourceLine, Supplier, render_model, reverse_units, to_credit,
};
use commerce::invoicing::pohoda::{self, Entry, PohodaExport, Rules, StatutoryRate};
use commerce::money::{Currency, Locale, Money, div_round_half_up};
use commerce::pricing::cart::{ChargeKind, ChargePortion};
use commerce::tax::{DistanceSalesMode, TaxRate, vat_from_gross};
use uuid::Uuid;

fn day(m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2027, m, d).unwrap()
}

fn rate(percent: &str) -> TaxRate {
    percent.parse().unwrap()
}

fn line(n: u128, name: &str, percent: &str, quantity: i32, total: i64) -> SourceLine {
    SourceLine {
        id: Uuid::from_u128(n),
        name: name.into(),
        options_label: String::new(),
        sku: format!("SKU-{n}"),
        quantity,
        unit_gross_minor: total / i64::from(quantity),
        total_minor: total,
        tax_rate: rate(percent),
        tax_minor: vat_from_gross(total, rate(percent)),
    }
}

fn charge(kind: ChargeKind, name: &str, portions: &[(&str, i64)]) -> SourceCharge {
    let portions: Vec<ChargePortion> = portions
        .iter()
        .map(|(percent, gross)| {
            let vat_minor = vat_from_gross(*gross, rate(percent));
            ChargePortion {
                tax_rate: rate(percent),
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

fn rounding(minor: i64) -> SourceCharge {
    SourceCharge {
        total_minor: minor,
        ..charge(ChargeKind::Rounding, "", &[])
    }
}

fn person(country: &str) -> Customer {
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

fn slovak_company() -> Customer {
    Customer {
        company: Some("Vzor & syn s.r.o.".into()),
        buyer_company: Some(Company {
            country: "SK".into(),
            name: "Vzor & syn s.r.o.".into(),
            registration_number: Some("50123456".into()),
            tax_number: Some("2120123456".into()),
            vat_number: Some("SK2120123456".into()),
        }),
        ..person("SK")
    }
}

fn czech_order() -> OrderSource {
    OrderSource {
        number: "100001".into(),
        locale: "cs-CZ".into(),
        currency: Currency::Czk,
        vat_payer: true,
        vat_treatment: VatTreatment::Standard,
        vat_country: None,
        lines: vec![
            line(1, "Tričko <M> & ponožky", "21", 3, 38_699),
            line(2, "Káva", "12", 2, 24_900),
        ],
        charges: vec![charge(
            ChargeKind::Shipping,
            "Zásilkovna",
            &[("21", 4_803), ("12", 3_097)],
        )],
        customer: person("CZ"),
    }
}

fn slovak_order() -> OrderSource {
    OrderSource {
        locale: "sk-SK".into(),
        currency: Currency::Eur,
        lines: vec![
            line(1, "Tričko", "23", 3, 3_333),
            line(2, "Minerálna voda", "19", 7, 623),
            line(3, "Kniha", "5", 1, 1_499),
        ],
        charges: vec![charge(
            ChargeKind::Shipping,
            "Kuriér",
            &[("23", 239), ("19", 45), ("5", 107)],
        )],
        customer: slovak_company(),
        ..czech_order()
    }
}

fn oss_order() -> OrderSource {
    OrderSource {
        customer: person("SK"),
        ..slovak_order()
    }
}

fn seller(country: &str) -> Supplier {
    let czech = country == "CZ";
    let pick = |cz: &str, sk: &str| (if czech { cz } else { sk }).to_owned();
    Supplier {
        name: pick("Demo obchod s.r.o.", "Obchod a syn s.r.o."),
        street: pick("Dlouhá 12", "Obchodná 1"),
        city: pick("Praha 1", "Bratislava"),
        postal_code: pick("110 00", "811 06"),
        country: country.into(),
        company_id: pick("123 45 678", "36123456"),
        vat_id: Some(pick("CZ12345678", "2020999999")),
        sk_ic_dph: (!czech).then(|| "SK2020999999".into()),
        registry: None,
        email: None,
        phone: None,
    }
}

fn issue(number: &str, country: &str, method: &str) -> Issue {
    Issue {
        number: number.into(),
        issued_on: day(1, 5),
        taxable_supply_date: day(1, 4),
        due_on: day(1, 19),
        supplier: seller(country),
        payment: PaymentInfo {
            method: method.into(),
            variable_symbol: "100001".into(),
            paid: method != "cod",
            bank_account: None,
        },
        rate: Some(Rate {
            currency: Currency::Eur,
            fixing_date: day(1, 4),
            amount: 1,
            rate_milli: 24_305,
        }),
        eur_rate: Some(EurRate {
            currency: Currency::Czk,
            fixing_date: day(1, 3),
            rate_micro: 25_346_500,
        }),
    }
}

fn entry(document: Document, ship_to: &str) -> Entry {
    Entry {
        document,
        ship_to_country: ship_to.into(),
        original_taxed_on: None,
    }
}

fn czech(src: &OrderSource, number: &str, method: &str, ship_to: &str) -> Entry {
    entry(document::invoice(src, issue(number, "CZ", method)), ship_to)
}

fn slovak(src: &OrderSource, number: &str, method: &str) -> Entry {
    entry(document::invoice(src, issue(number, "SK", method)), "SK")
}

fn refunded_piece(src: &OrderSource, country: &str, number: &str, ship_to: &str) -> Entry {
    let invoice = document::invoice(src, issue("FV202700001", country, "stripe"));
    let mut kept = src.clone();
    let line = &mut kept.lines[0];
    let (total, vat) = (line.total_minor, line.tax_minor);
    let (piece, piece_vat) = reverse_units(line.quantity, total, vat, Reversed::default(), 1);
    line.quantity -= 1;
    line.total_minor -= piece;
    line.tax_minor -= piece_vat;
    let note = document::credit_note(
        &kept,
        Issue {
            issued_on: day(1, 20),
            taxable_supply_date: day(1, 20),
            due_on: day(1, 20),
            ..issue(number, country, "stripe")
        },
        to_credit(&invoice, &[], &kept),
        OriginalRef {
            id: Uuid::from_u128(9),
            number: "FV202700001".into(),
            issued_on: day(1, 5),
        },
        None,
    );
    Entry {
        original_taxed_on: Some(day(1, 4)),
        ..entry(note, ship_to)
    }
}

fn rules() -> Rules {
    let known = [
        ("CZ", "standard", "21"),
        ("CZ", "reduced", "12"),
        ("SK", "standard", "23"),
        ("SK", "reduced", "19"),
        ("SK", "second_reduced", "5"),
        ("NL", "standard", "21"),
        ("NL", "reduced", "9"),
    ];
    Rules {
        rates: known
            .map(|(country, code, percent)| StatutoryRate {
                country: country.into(),
                code: code.into(),
                rate: rate(percent),
                valid_from: NaiveDate::from_ymd_opt(2025, 7, 1).unwrap(),
            })
            .into(),
        distance_sales: DistanceSalesMode::Destination,
    }
}

fn made(entries: &[Entry], rules: &Rules) -> Result<String, platform::Error> {
    let january = PohodaExport {
        from: day(1, 1),
        to: day(1, 31),
    };
    pohoda::xml(Uuid::from_u128(7), &january, entries, rules)
        .map(|xml| String::from_utf8(xml).unwrap())
}

fn file(entries: &[Entry]) -> String {
    made(entries, &rules()).unwrap()
}

fn one(entry: &Entry) -> String {
    file(std::slice::from_ref(entry))
}

fn values<'a>(xml: &'a str, tag: &str) -> Vec<&'a str> {
    let (open, close) = (format!("<{tag}"), format!("</{tag}>"));
    xml.split(&open)
        .skip(1)
        .filter(|rest| rest.starts_with(['>', ' ']))
        .map(|rest| {
            let element = rest.split(&close).next().unwrap();
            element.split_once('>').unwrap().1
        })
        .collect()
}

fn total(xml: &str, tag: &str) -> i64 {
    let minor = |value: &str| {
        let (units, cents) = value.split_once('.').unwrap();
        assert_eq!(cents.len(), 2, "{value}");
        format!("{units}{cents}").parse::<i64>().unwrap()
    };
    values(xml, tag).into_iter().map(minor).sum()
}

/// The net price and the VAT POHODA computes itself, by the rules Stormware publishes for a line of
/// a document: the Slovak edition takes the VAT out of a price with VAT, the Czech one the base.
fn computed_by_pohoda(item: &str, rate: TaxRate) -> [(i64, i64); 2] {
    let quantity: i64 = values(item, "inv:quantity")[0].parse().unwrap();
    let price = quantity * total(item, "typ:unitPrice");
    let part = |of: i64, over: i64| {
        let exact = i128::from(price.abs()) * i128::from(of);
        i64::try_from(div_round_half_up(exact, over.into())).unwrap() * price.signum()
    };
    let percent = i64::from(rate.hundredths());
    if values(item, "inv:payVAT") == ["false"] {
        return [(price, part(percent, 10_000)); 2];
    }
    let (vat, base) = (
        part(percent, 10_000 + percent),
        part(10_000, 10_000 + percent),
    );
    [(price - vat, vat), (base, price - base)]
}

fn adds_up_to_the_pdf(entry: &Entry) {
    let d = &entry.document;
    let xml = one(entry);
    let printed = &render_model(d)["totals"];
    let shown = |minor: i64| Money::new(minor, d.currency).format(Locale::from_tag(&d.locale));
    let by_pohoda = values(&xml, "inv:roundingDocument") != ["none"];
    let rounded: i64 = d
        .lines
        .iter()
        .filter(|l| by_pohoda && l.kind == LineKind::Rounding)
        .map(|l| l.gross_minor)
        .sum();

    let mut gross = rounded;
    let printed_lines = d
        .lines
        .iter()
        .filter(|l| !by_pohoda || l.kind != LineKind::Rounding);
    let items = values(&xml, "inv:invoiceItem");
    assert_eq!(items.len(), printed_lines.clone().count());
    for (item, line) in items.into_iter().zip(printed_lines) {
        let (net, vat) = (total(item, "typ:price"), total(item, "typ:priceVAT"));
        assert_eq!((net, vat), (line.net_minor, line.vat_minor), "{item}");
        let tolerance = i64::from(values(item, "inv:payVAT") == ["false"]);
        for own in computed_by_pohoda(item, line.vat_rate.unwrap_or(TaxRate::ZERO)) {
            assert_eq!(
                net, own.0,
                "POHODA takes our VAT only with its own net price: {item}"
            );
            assert!((vat - own.1).abs() <= tolerance, "{own:?} {item}");
        }
        gross += net + vat;
    }
    assert_eq!(printed["gross"], shown(gross), "{}", d.number);
    assert_eq!(printed["vat"], shown(total(&xml, "typ:priceVAT")));
    assert_eq!(printed["net"], shown(total(&xml, "typ:price") + rounded));

    let summary = if values(&xml, "inv:homeCurrency").is_empty() {
        total(&xml, "typ:priceSum")
    } else {
        assert_eq!(total(&xml, "typ:priceRound"), rounded);
        [
            "typ:priceNone",
            "typ:priceLowSum",
            "typ:priceHighSum",
            "typ:price3Sum",
            "typ:priceRound",
        ]
        .iter()
        .map(|tag| total(&xml, tag))
        .sum()
    };
    assert_eq!(printed["gross"], shown(summary), "{}", d.number);
}

fn czech_entries() -> Vec<Entry> {
    let mut cash = czech_order();
    cash.charges.push(rounding(1));
    let mut euros = czech_order();
    euros.currency = Currency::Eur;
    let exempt = OrderSource {
        vat_treatment: VatTreatment::IntraEuExempt,
        currency: Currency::Eur,
        lines: vec![line(1, "Tričko", "0", 3, 1_268)],
        charges: vec![charge(ChargeKind::Shipping, "PPL", &[("0", 317)])],
        customer: slovak_company(),
        ..czech_order()
    };
    vec![
        czech(&czech_order(), "FV202700001", "stripe", "CZ"),
        czech(&cash, "FV202700002", "cod", "CZ"),
        czech(&euros, "FV202700003", "bank_transfer", "CZ"),
        czech(&exempt, "FV202700004", "stripe", "SK"),
        czech(&oss_order(), "FV202700005", "stripe", "SK"),
        refunded_piece(&czech_order(), "CZ", "DB202700001", "CZ"),
        refunded_piece(&oss_order(), "CZ", "DB202700002", "SK"),
        Entry {
            original_taxed_on: NaiveDate::from_ymd_opt(2026, 12, 30),
            ..refunded_piece(&oss_order(), "CZ", "DB202700003", "SK")
        },
    ]
}

fn slovak_entries() -> Vec<Entry> {
    let mut cash = slovak_order();
    cash.charges.push(rounding(-1));
    let mut crowns = slovak_order();
    crowns.currency = Currency::Czk;
    vec![
        slovak(&slovak_order(), "FV202700001", "stripe"),
        slovak(&cash, "FV202700002", "cod"),
        slovak(&crowns, "FV202700003", "stripe"),
        refunded_piece(&slovak_order(), "SK", "DB202700001", "SK"),
        refunded_piece(&two_pieces(), "SK", "DB202700002", "SK"),
    ]
}

fn two_pieces() -> OrderSource {
    OrderSource {
        lines: vec![line(1, "Tričko", "23", 2, 2_004)],
        charges: Vec::new(),
        ..slovak_order()
    }
}

fn untaxed_entries() -> Vec<Entry> {
    let src = OrderSource {
        vat_payer: false,
        ..czech_order()
    };
    vec![
        czech(&src, "FV202700001", "stripe", "CZ"),
        refunded_piece(&src, "CZ", "DB202700001", "CZ"),
    ]
}

#[test]
fn every_document_adds_up_to_its_pdf() {
    for entry in [czech_entries(), slovak_entries(), untaxed_entries()].concat() {
        adds_up_to_the_pdf(&entry);
    }
}

#[test]
fn files_match_golden() {
    for (name, entries) in [
        ("cz", czech_entries()),
        ("sk", slovak_entries()),
        ("cz-non-payer", untaxed_entries()),
    ] {
        let xml = file(&entries);
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/golden")
            .join(format!("pohoda-{name}.xml"));
        if std::env::var_os("UPDATE_GOLDEN").is_some() {
            std::fs::write(&path, &xml).unwrap();
            continue;
        }
        let expected = std::fs::read_to_string(&path)
            .unwrap_or_else(|_| panic!("missing {}: run with UPDATE_GOLDEN=1", path.display()));
        assert_eq!(xml, expected, "golden file {name} differs");
    }
}

#[test]
fn a_document_keeps_its_number_and_ids_in_every_export() {
    let entries = czech_entries();
    for xml in [file(&entries), one(&entries[1])] {
        assert!(xml.contains("id=\"00000000-0000-0000-0000-000000000007\" ico=\"12345678\""));
        assert!(xml.contains("<dat:dataPackItem version=\"2.0\" id=\"FV202700002\">"));
        assert!(xml.contains(
            "<typ:numberRequested checkDuplicity=\"true\">FV202700002</typ:numberRequested>"
        ));
    }
}

#[test]
fn a_czech_invoice_in_crowns() {
    let xml = one(&czech_entries()[0]);
    assert_eq!(values(&xml, "inv:invoiceType"), ["issuedInvoice"]);
    assert_eq!(values(&xml, "inv:date"), ["2027-01-05"]);
    assert_eq!(values(&xml, "inv:dateTax"), ["2027-01-04"]);
    assert_eq!(values(&xml, "inv:dateDue"), ["2027-01-19"]);
    assert_eq!(values(&xml, "inv:symVar"), ["100001"]);
    assert_eq!(values(&xml, "typ:classificationVATType"), ["inland"]);
    assert_eq!(values(&xml, "inv:rateVAT"), ["high", "low", "high", "low"]);
    assert_eq!(values(&xml, "typ:name"), ["Jana Nováková"]);
    assert_eq!(values(&xml, "inv:roundingDocument"), ["none"]);
    assert!(values(&xml, "inv:foreignCurrency").is_empty());
    assert_eq!(values(&xml, "typ:priceHighSum"), ["435.02"]);
}

#[test]
fn pieces_whose_price_does_not_divide_go_as_one() {
    let xml = one(&czech_entries()[0]);
    let items = values(&xml, "inv:invoiceItem");
    let shown = |i: usize| {
        let of = |tag| values(items[i], tag)[0];
        (of("inv:quantity"), of("inv:text"), of("typ:unitPrice"))
    };
    assert_eq!(
        shown(0),
        ("1", "3 × Tričko &lt;M&gt; &amp; ponožky", "386.99")
    );
    assert_eq!(shown(1), ("2", "Káva", "124.50"));
}

#[test]
fn cash_is_rounded_the_way_pohoda_rounds_a_document() {
    let crowns = one(&czech_entries()[1]);
    assert_eq!(values(&crowns, "inv:roundingDocument"), ["math2one"]);
    assert_eq!(values(&crowns, "typ:priceRound"), ["0.01"]);
    assert_eq!(values(&crowns, "typ:paymentType"), ["delivery"]);
    let euros = one(&slovak_entries()[1]);
    assert_eq!(values(&euros, "inv:roundingDocument"), ["math5cent"]);
    assert_eq!(values(&euros, "typ:priceRound"), ["-0.01"]);
}

#[test]
fn a_rounding_pohoda_would_not_make_is_a_line() {
    let mut src = czech_order();
    src.lines = vec![line(1, "Samolepka", "21", 1, 40)];
    src.charges = vec![rounding(60)];
    let up = czech(&src, "FV202700009", "cod", "CZ");
    let xml = one(&up);
    assert_eq!(values(&xml, "inv:roundingDocument"), ["none"]);
    assert_eq!(values(&xml, "typ:unitPrice"), ["0.40", "0.60"]);
    assert_eq!(
        values(&xml, "typ:classificationVATType"),
        ["inland", "nonSubsume"]
    );
    adds_up_to_the_pdf(&up);

    src.lines = vec![line(1, "Samolepka", "21", 1, 160)];
    src.charges = vec![charge(ChargeKind::Rounding, "", &[("21", 40)])];
    let taxed = czech(&src, "FV202700010", "cod", "CZ");
    assert_eq!(values(&one(&taxed), "inv:rateVAT"), ["high", "high"]);
    adds_up_to_the_pdf(&taxed);
}

#[test]
fn euros_of_a_czech_shop_have_the_rate_of_the_invoice() {
    let xml = one(&czech_entries()[2]);
    assert!(values(&xml, "inv:homeCurrency").is_empty());
    assert_eq!(values(&xml, "typ:rate"), ["24.305"]);
    assert_eq!(values(&xml, "typ:amount"), ["1"]);
    assert!(values(&xml, "typ:currency")[0].contains("<typ:ids>EUR</typ:ids>"));
    assert_eq!(values(&xml, "typ:paymentType"), ["draft"]);
}

#[test]
fn crowns_of_a_slovak_shop_have_the_rate_per_euro() {
    let xml = one(&slovak_entries()[2]);
    assert!(values(&xml, "inv:homeCurrency").is_empty());
    assert!(values(&xml, "typ:currency")[0].contains("<typ:ids>CZK</typ:ids>"));
    assert_eq!(values(&xml, "typ:rate"), ["25.346500"]);
    assert_eq!(values(&xml, "typ:amount"), ["1"]);
    assert_eq!(
        values(&xml, "inv:typeCalculateVATForeignCurrency"),
        ["localAmount"]
    );
}

#[test]
fn a_credit_note_names_its_invoice_and_is_negative() {
    let xml = one(&czech_entries()[5]);
    assert_eq!(values(&xml, "inv:invoiceType"), ["issuedCorrectiveTax"]);
    assert_eq!(
        values(&xml, "inv:text")[0],
        "Opravný daňový doklad k faktuře FV202700001"
    );
    assert!(values(&xml, "typ:unitPrice")[0].starts_with('-'));

    let xml = one(&slovak_entries()[3]);
    assert_eq!(values(&xml, "inv:invoiceType"), ["issuedCreditNotice"]);
    assert_eq!(values(&xml, "inv:originalDocumentNumber"), ["FV202700001"]);
    assert_eq!(
        values(&xml, "inv:text")[0],
        "Dobropis k faktúre FV202700001"
    );
}

#[test]
fn goods_for_a_company_in_another_eu_country_are_exempt() {
    let xml = one(&czech_entries()[3]);
    assert!(values(&xml, "inv:classificationVAT")[0].contains("<typ:ids>UDdodEU</typ:ids>"));
    assert_eq!(values(&xml, "inv:rateVAT"), ["none", "none"]);
    assert_eq!(values(&xml, "typ:dic"), ["SK2120123456"]);
    assert_eq!(values(&xml, "typ:company"), ["Vzor &amp; syn s.r.o."]);
    assert!(values(&xml, "inv:MOSS").is_empty());
}

#[test]
fn a_sale_with_the_vat_of_the_buyers_country_is_oss() {
    let xml = one(&czech_entries()[4]);
    assert!(values(&xml, "inv:MOSS")[0].contains("<typ:ids>SK</typ:ids>"));
    assert!(values(&xml, "inv:classificationVAT").is_empty());
    assert_eq!(
        values(&xml, "inv:rateVAT")[..3],
        ["historyHigh", "historyLow", "historyLow"]
    );
    assert_eq!(values(&xml, "inv:percentVAT")[..3], ["23", "19", "5"]);
    assert_eq!(values(&xml, "inv:typeServiceMOSS").len(), 6);

    let note = one(&czech_entries()[6]);
    assert!(values(&note, "inv:MOSS")[0].contains("<typ:ids>SK</typ:ids>"));
    assert_eq!(
        values(&note, "inv:dateTaxOriginalDocumentMOSS"),
        ["2027-01-04"]
    );
}

#[test]
fn the_rates_of_the_document_say_whose_vat_it_has() {
    use DistanceSalesMode::{Destination, OriginThreshold};
    let is_oss = |src: &OrderSource, ship_to: &str, distance_sales| {
        let rules = Rules {
            distance_sales,
            ..rules()
        };
        let sold = czech(src, "FV202700001", "stripe", ship_to);
        made(&[sold], &rules).unwrap().contains("<inv:MOSS>")
    };
    assert!(!is_oss(&czech_order(), "SK", Destination));
    assert!(is_oss(&oss_order(), "SK", OriginThreshold));
    let mut same_rate = czech_order();
    same_rate.lines = vec![line(1, "Tričko", "21", 1, 1_000)];
    same_rate.charges.clear();
    assert!(is_oss(&same_rate, "NL", Destination));
    assert!(!is_oss(&same_rate, "NL", OriginThreshold));
    assert!(!is_oss(&same_rate, "CZ", Destination));
}

#[test]
fn a_document_that_keeps_its_vat_country_does_not_follow_the_shops_setting() {
    use DistanceSalesMode::{Destination, OriginThreshold};
    let mut src = czech_order();
    src.lines = vec![line(1, "Tričko", "21", 2, 2_000)];
    src.charges.clear();
    let moss = |vat_country: &str, distance_sales| {
        let src = OrderSource {
            vat_country: Some(vat_country.into()),
            ..src.clone()
        };
        let rules = Rules {
            distance_sales,
            ..rules()
        };
        let sold = czech(&src, "FV202700001", "stripe", "NL");
        let returned = refunded_piece(&src, "CZ", "DB202700001", "NL");
        [sold, returned].map(|e| {
            made(&[e], &rules)
                .unwrap()
                .contains("<typ:ids>NL</typ:ids>")
        })
    };
    assert_eq!(moss("CZ", Destination), [false, false]);
    assert_eq!(moss("NL", OriginThreshold), [true, true]);
}

#[test]
fn a_document_stored_without_its_vat_country_can_still_be_read() {
    let stored = serde_json::to_value(&czech_entries()[0].document).unwrap();
    assert!(stored.get("vat_country").is_none());
    let read: Document = serde_json::from_value(stored).unwrap();
    assert_eq!(read.vat_country, None);
}

/// Stormware, release January 2022: a corrective document taxed in the month after the quarter of
/// the sale goes to the corrections only with the flag. In other months POHODA decides by the two
/// dates and does not let the flag change.
#[test]
fn a_credit_note_of_the_month_after_the_quarter_goes_to_the_corrections() {
    let flag = |sold: NaiveDate, credited: NaiveDate| {
        let mut note = refunded_piece(&oss_order(), "CZ", "DB202700001", "SK");
        note.original_taxed_on = Some(sold);
        note.document.taxable_supply_date = credited;
        let xml = one(&note);
        values(&xml, "inv:correctionMOSS") == ["true"]
    };
    let december = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
    let october = NaiveDate::from_ymd_opt(2026, 10, 1).unwrap();
    assert!(flag(day(3, 30), day(4, 11)));
    assert!(flag(day(1, 1), day(4, 30)));
    assert!(flag(december, day(1, 1)));
    assert!(flag(october, day(1, 31)));
    assert!(!flag(day(1, 4), day(1, 20)));
    assert!(!flag(day(1, 4), day(3, 31)));
    assert!(!flag(day(3, 30), day(5, 1)));
    assert!(!flag(december, day(4, 1)));
    let at_home = one(&refunded_piece(&czech_order(), "CZ", "DB202700001", "CZ"));
    assert!(values(&at_home, "inv:correctionMOSS").is_empty());
}

#[test]
fn a_line_pohoda_would_split_differently_goes_by_its_net_price() {
    let sent = |e: &Entry| {
        adds_up_to_the_pdf(e);
        let xml = one(e);
        let of = |tag| values(&xml, tag)[0].to_owned();
        let price = [of("typ:unitPrice"), of("typ:price"), of("typ:priceVAT")];
        (of("inv:payVAT"), price)
    };
    let by_net = |price: [&str; 3]| ("false".to_owned(), price.map(str::to_owned));
    let half = refunded_piece(&two_pieces(), "SK", "DB202700001", "SK");
    assert_eq!(sent(&half), by_net(["-8.14", "-8.14", "-1.88"]));
    let half_czech = refunded_piece(&two_pieces(), "CZ", "DB202700001", "SK");
    assert_eq!(sent(&half_czech), by_net(["-8.14", "-8.14", "-1.88"]));

    let mut tie = czech_order();
    tie.lines = vec![line(1, "Rohlík", "12", 1, 350)];
    tie.charges.clear();
    let tie = czech(&tie, "FV202700001", "stripe", "CZ");
    assert_eq!(sent(&tie), by_net(["3.12", "3.12", "0.38"]));
}

#[test]
fn a_rate_that_no_longer_applies_goes_with_its_percent() {
    let mut rules = rules();
    rules.rates.push(StatutoryRate {
        country: "CZ".into(),
        code: "standard".into(),
        rate: rate("22"),
        valid_from: day(1, 10),
    });
    let before = made(&czech_entries()[..1], &rules).unwrap();
    assert_eq!(values(&before, "inv:rateVAT")[0], "high");
    let after = made(&czech_entries()[5..6], &rules).unwrap();
    assert_eq!(values(&after, "inv:rateVAT"), ["historyHigh"]);
    assert_eq!(values(&after, "inv:percentVAT"), ["21"]);
}

#[test]
fn a_shop_that_does_not_pay_vat() {
    let xml = one(&untaxed_entries()[0]);
    assert_eq!(values(&xml, "typ:classificationVATType"), ["nonSubsume"]);
    assert!(values(&xml, "inv:rateVAT").iter().all(|r| *r == "none"));
    assert!(values(&xml, "inv:dateTax").is_empty());
}

#[test]
fn a_slovak_shop_has_three_rates_and_both_tax_numbers() {
    let xml = one(&slovak_entries()[0]);
    assert!(xml.contains("ico=\"36123456\""));
    assert_eq!(values(&xml, "inv:rateVAT")[..3], ["high", "low", "third"]);
    assert_eq!(values(&xml, "typ:dic"), ["2120123456"]);
    assert_eq!(values(&xml, "typ:icDph"), ["SK2120123456"]);
    assert_eq!(values(&xml, "typ:price3Sum"), ["16.06"]);
}

#[test]
fn a_file_belongs_to_one_czech_or_slovak_company() {
    let refused = |entries: &[Entry]| made(entries, &rules()).unwrap_err().code().to_owned();
    assert_eq!(refused(&[]), "no_invoices_in_period");
    let mixed = [&czech_entries()[..1], &slovak_entries()[..1]].concat();
    assert_eq!(refused(&mixed), "pohoda_several_companies");
    let mut german = czech_entries()[0].clone();
    german.document.supplier.country = "DE".into();
    assert_eq!(refused(&[german]), "pohoda_other_country");
}

#[test]
fn texts_of_customers_fit_the_schema() {
    let mut e = czech_entries()[0].clone();
    e.document.customer.street = "Ž".repeat(200);
    e.document.customer.city = "Br\u{0}no\n".into();
    e.document.lines[0].name = "Š".repeat(200);
    let xml = one(&e);
    assert_eq!(values(&xml, "typ:street")[0].chars().count(), 64);
    assert_eq!(values(&xml, "typ:city"), ["Brno"]);
    let item = values(&xml, "inv:invoiceItem")[0];
    assert_eq!(values(item, "inv:text")[0].chars().count(), 90);
}
