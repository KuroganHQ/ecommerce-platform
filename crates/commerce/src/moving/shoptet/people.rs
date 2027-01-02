//! Customers and orders of Shoptet.

use super::words::{country, finished};
use super::{Files, MAX_BATCH, number, owned, said};
use crate::moving::decimal::Decimal;
use crate::moving::reader::{Batch, ReadError};
use crate::moving::record::{Address, Charge, Customer, Data, Line, Order, Record};
use crate::moving::tabular::{Column, Row, Table, column, note, required};

pub const CUSTOMERS: &[Column] = &[
    required("email", &["E-mail"]),
    column("guid", &[]),
    column("phone", &["Telefon"]),
    column("billingFullName", &["Jméno"]),
    column("billingCompany", &["Firma"]),
    column("companyId", &["IČO", "IČ"]),
    column("vatId", &["DIČ"]),
    column("billingStreet", &["Ulice"]),
    column("billingHouseNumber", &["Číslo popisné"]),
    column("billingCity", &["Město"]),
    column("billingZip", &["PSČ"]),
    column("billingCountry", &["Země"]),
    column("shippingFullName", &[]),
    column("shippingCompany", &[]),
    column("shippingStreet", &[]),
    column("shippingHouseNumber", &[]),
    column("shippingCity", &[]),
    column("shippingZip", &[]),
    column("shippingCountry", &[]),
    column("customerGroup", &[]),
    column("extraDiscountPct", &[]),
    column("pricelistName", &[]),
];

/// Shoptet documents no header of its order file. Beside the names of its API these are the words
/// of its admin; the merchant matches the rest.
pub const ORDERS: &[Column] = &[
    required("code", &["orderCode", "Číslo objednávky", "Kód objednávky"]),
    required(
        "date",
        &[
            "creationTime",
            "Datum",
            "Datum vytvoření",
            "Datum objednávky",
        ],
    ),
    required(
        "total",
        &[
            "totalPriceWithVat",
            "Celková cena s DPH",
            "Cena celkem s DPH",
            "Celkem s DPH",
        ],
    ),
    column("currency", &["currencyCode", "Měna"]),
    column("email", &["E-mail"]),
    column("phone", &["Telefon"]),
    column("status", &["statusName", "Stav", "Stav objednávky"]),
    column("totalVat", &["totalPriceVat", "DPH celkem"]),
    column("remark", &["Poznámka zákazníka", "Poznámka"]),
    column(
        "billingFullName",
        &["billFullName", "Jméno", "Fakturační jméno"],
    ),
    column("billingCompany", &["billCompany", "Firma"]),
    column("companyId", &["IČO", "IČ"]),
    column("vatId", &["DIČ"]),
    column("billingStreet", &["billStreet", "Ulice"]),
    column("billingHouseNumber", &["billHouseNumber", "Číslo popisné"]),
    column("billingCity", &["billCity", "Město"]),
    column("billingZip", &["billZip", "PSČ"]),
    column(
        "billingCountry",
        &["billCountryName", "billCountry", "Země"],
    ),
    column("shippingFullName", &["deliveryFullName"]),
    column("shippingCompany", &["deliveryCompany"]),
    column("shippingStreet", &["deliveryStreet"]),
    column("shippingHouseNumber", &["deliveryHouseNumber"]),
    column("shippingCity", &["deliveryCity"]),
    column("shippingZip", &["deliveryZip"]),
    column(
        "shippingCountry",
        &["deliveryCountryName", "deliveryCountry"],
    ),
    column("shippingName", &["Způsob dopravy", "Doprava"]),
    column("paymentName", &["billingMethod", "Způsob platby", "Platba"]),
    column("itemType", &["orderItemType", "Typ položky"]),
    column("itemCode", &["Kód položky", "Kód produktu"]),
    column("itemName", &["Název položky", "Název produktu"]),
    column("itemVariant", &["itemVariantName", "Varianta"]),
    column("itemAmount", &["Množství", "Počet"]),
    column(
        "itemUnitPrice",
        &["itemUnitPriceWithVat", "Jednotková cena s DPH"],
    ),
    column(
        "itemTotalPrice",
        &["itemTotalPriceWithVat", "Cena položky s DPH"],
    ),
];

fn join(parts: [Option<&str>; 2]) -> Option<String> {
    let parts: Vec<&str> = parts.into_iter().flatten().collect();
    (!parts.is_empty()).then(|| parts.join(" "))
}

/// The address whose fields start with `kind`, `None` when the row has none of them.
fn address(t: &Table<'_>, row: &Row, kind: &str) -> Option<Address> {
    let of = |field: &str| t.get(row, &format!("{kind}{field}"));
    let street = join([of("Street"), of("HouseNumber")]);
    if street.is_none() && of("City").is_none() && of("FullName").is_none() {
        return None;
    }
    let billing = kind == "billing";
    let own = |field: &str| owned(t.get(row, field)).filter(|_| billing);
    Some(Address {
        name: owned(of("FullName")),
        company: owned(of("Company")),
        company_id: own("companyId"),
        vat_id: own("vatId"),
        street,
        city: owned(of("City")),
        postal_code: owned(of("Zip")),
        country: of("Country").and_then(country),
        phone: owned(t.get(row, "phone")),
    })
}

enum Item {
    Goods,
    Shipping,
    Payment,
    Discount,
}

fn kind(t: &Table<'_>, row: &Row) -> Item {
    let code = t.get(row, "itemCode").unwrap_or_default();
    // Without a type column Shoptet's own codes of charges tell them from goods.
    let charge = |prefix: &str| {
        let rest = code.strip_prefix(prefix);
        rest.is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
    };
    match t
        .get(row, "itemType")
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("shipping") => Item::Shipping,
        Some("billing" | "payment") => Item::Payment,
        Some("discount-coupon" | "volume-discount" | "discount") => Item::Discount,
        Some(_) => Item::Goods,
        None if charge("SHIPPING") => Item::Shipping,
        None if charge("BILLING") => Item::Payment,
        None => Item::Goods,
    }
}

fn add(sum: &mut Option<Decimal>, amount: Option<Decimal>) {
    let minor = |d: Decimal| d.minor(2).unwrap_or(0);
    if let Some(amount) = amount {
        let total = sum.map_or(0, minor) + minor(amount);
        let sign = if total < 0 { "-" } else { "" };
        let (whole, cents) = (total.abs() / 100, total.abs() % 100);
        *sum = Decimal::parse(&format!("{sign}{whole}.{cents:02}"));
    }
}

impl Files {
    pub(super) async fn customers(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let Some(file) = self.file("customers") else {
            return Ok(Batch::default());
        };
        let t = Table { file };
        let part = self
            .stored("customers", file)
            .groups(after, MAX_BATCH, |_, _, _| false)
            .await?;
        let mut batch = Batch {
            next: part.next,
            ..Batch::default()
        };
        for row in part.items.into_iter().flatten() {
            let at = self.at("customers", &row);
            let Some(email) = t.get(&row, "email").filter(|e| e.contains('@')) else {
                batch.skipped.push(note("customer_without_email", at));
                continue;
            };
            let email = email.to_lowercase();
            let mut notes = Vec::new();
            let special = ["extraDiscountPct", "pricelistName"].iter().any(|f| {
                t.get(&row, f)
                    .is_some_and(|v| !v.trim_matches(['0', ',', '.']).is_empty())
            });
            if special {
                notes.push(said("customer_prices", "customerGroup", &at));
            }
            let billing = address(&t, &row, "billing");
            let shipping = address(&t, &row, "shipping");
            let name = |a: &Option<Address>| {
                let a = a.as_ref()?;
                a.name.clone().or_else(|| a.company.clone())
            };
            let name = name(&billing).or_else(|| name(&shipping));
            let mut addresses: Vec<Address> = billing.into_iter().collect();
            let same = |a: &Address, b: &Address| {
                (&a.street, &a.city, &a.postal_code) == (&b.street, &b.city, &b.postal_code)
            };
            addresses.extend(shipping.filter(|s| !addresses.iter().any(|b| same(b, s))));
            batch.records.push(Record {
                id: owned(t.get(&row, "guid")).unwrap_or_else(|| email.clone()),
                old_urls: Vec::new(),
                notes,
                data: Data::Customer(Customer {
                    email,
                    name,
                    phone: owned(t.get(&row, "phone")),
                    locale: None,
                    addresses,
                }),
            });
        }
        Ok(batch)
    }

    pub(super) async fn orders(&self, after: Option<&str>) -> Result<Batch, ReadError> {
        let Some(file) = self.file("orders") else {
            return Ok(Batch::default());
        };
        let t = Table { file };
        let part = self
            .stored("orders", file)
            .groups(after, MAX_BATCH, |t, a, b| {
                t.get(a, "code").is_some() && t.get(a, "code") == t.get(b, "code")
            })
            .await?;
        let mut batch = Batch {
            next: part.next,
            ..Batch::default()
        };
        for rows in part.items {
            match self.order(&t, &rows) {
                Ok(record) => batch.records.push(record),
                Err(code) => batch.skipped.push(note(code, self.at("orders", &rows[0]))),
            }
        }
        Ok(batch)
    }

    fn order(&self, t: &Table<'_>, rows: &[Row]) -> Result<Record, &'static str> {
        let first = &rows[0];
        let shared = |f: &str| rows.iter().find_map(|r| t.get(r, f));
        let number_ = shared("code").ok_or("row_incomplete")?;
        let placed_at = self.moment(shared("date")).ok_or("order_date_unreadable")?;
        let total = shared("total")
            .and_then(number)
            .filter(|n| !n.is_negative())
            .ok_or("order_total_unreadable")?;
        let status = owned(shared("status"));
        let mut notes = Vec::new();
        if !status.as_deref().is_some_and(finished) {
            notes.push(note("order_open", number_));
        }
        let (mut shipping, mut payment) = (None, None);
        let mut discount = None;
        let mut lines = Vec::new();
        for row in rows {
            let Some(name) = t.get(row, "itemName") else {
                continue;
            };
            let quantity = t.get(row, "itemAmount").and_then(number);
            let unit_price = t.get(row, "itemUnitPrice").and_then(number);
            let once = quantity.is_none_or(|q| q.whole() == Some(1));
            let sum = t.get(row, "itemTotalPrice").and_then(number);
            let sum = sum.or(unit_price.filter(|_| once));
            let charge = || Charge {
                name: name.to_owned(),
                amount: sum,
            };
            match kind(t, row) {
                Item::Shipping => shipping = Some(charge()),
                Item::Payment => payment = Some(charge()),
                Item::Discount => add(&mut discount, sum.map(Decimal::abs)),
                Item::Goods => {
                    let variant = t.get(row, "itemVariant").filter(|v| !name.contains(v));
                    lines.push(Line {
                        product: None,
                        sku: owned(t.get(row, "itemCode")),
                        name: variant.map_or(name.to_owned(), |v| format!("{name}, {v}")),
                        quantity: quantity.or(Decimal::parse("1")).ok_or("row_incomplete")?,
                        total: sum,
                        unit_price,
                    });
                }
            }
        }
        let named = |f: &str| {
            shared(f).map(|name| Charge {
                name: name.to_owned(),
                amount: None,
            })
        };
        Ok(Record {
            id: number_.to_owned(),
            old_urls: Vec::new(),
            notes,
            data: Data::Order(Box::new(Order {
                number: number_.to_owned(),
                placed_at,
                customer: None,
                email: shared("email").map(str::to_lowercase),
                phone: owned(shared("phone")),
                status,
                currency: shared("currency")
                    .unwrap_or(&self.defaults.currency)
                    .to_ascii_uppercase(),
                total,
                tax: shared("totalVat").and_then(number),
                discount,
                shipping: shipping.or_else(|| named("shippingName")),
                payment: payment.or_else(|| named("paymentName")),
                lines,
                refunds: Vec::new(),
                billing: address(t, first, "billing"),
                delivery: address(t, first, "shipping"),
                note: owned(shared("remark")),
            })),
        })
    }
}
