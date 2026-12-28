use chrono::{DateTime, Utc};
use platform::Error;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::markets::invalid;
use crate::tax::{TaxProfile, is_eu};

/// The numbers of a company that buys. Its name and country are those of the billing address.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CompanyInput {
    /// IČO. Required for Czech and Slovak companies (8 digits).
    #[serde(default)]
    pub registration_number: Option<String>,
    /// Slovak DIČ (10 digits). Required for Slovak companies, refused for others.
    #[serde(default)]
    pub tax_number: Option<String>,
    /// VAT identification number with its country prefix: Czech DIČ, Slovak IČ DPH, or the
    /// number of another EU country.
    #[serde(default)]
    pub vat_number: Option<String>,
}

/// The company that buys, as stored on the order and printed on its invoice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Company {
    /// ISO 3166-1 alpha-2.
    pub country: String,
    pub name: String,
    /// IČO.
    pub registration_number: Option<String>,
    /// Slovak DIČ.
    pub tax_number: Option<String>,
    /// Czech DIČ, Slovak IČ DPH, or another EU VAT number, with its country prefix.
    pub vat_number: Option<String>,
}

impl Company {
    pub fn new(country: &str, name: Option<&str>, input: &CompanyInput) -> Result<Self, Error> {
        let name =
            name.ok_or_else(|| invalid("company_name_required", "enter the name of the company"))?;
        let registration_number = compact(input.registration_number.as_deref());
        let registration_ok = match (country, registration_number.as_deref()) {
            ("CZ" | "SK", n) => n.is_some_and(|n| digits(n, 8, 8)),
            (_, None) => true,
            (_, Some(n)) => n.len() <= 20 && n.bytes().all(|b| b.is_ascii_alphanumeric()),
        };
        if !registration_ok {
            return Err(invalid(
                "invalid_registration_number",
                "a Czech or Slovak company needs its 8-digit registration number (IČO)",
            ));
        }
        let tax_number = compact(input.tax_number.as_deref());
        let tax_ok = match (country, tax_number.as_deref()) {
            ("SK", n) => n.is_some_and(|n| digits(n, 10, 10)),
            (_, n) => n.is_none(),
        };
        if !tax_ok {
            return Err(invalid(
                "invalid_tax_number",
                "a Slovak company needs its 10-digit DIČ; other companies have none",
            ));
        }
        let vat_number = compact(input.vat_number.as_deref());
        if vat_number
            .as_deref()
            .is_some_and(|n| !vat_number_fits(country, n))
        {
            return Err(invalid(
                "invalid_vat_number",
                format!("not a VAT number of {country}, prefix included"),
            ));
        }
        Ok(Self {
            country: country.to_owned(),
            name: name.to_owned(),
            registration_number,
            tax_number,
            vat_number,
        })
    }
}

pub(crate) fn compact(v: Option<&str>) -> Option<String> {
    v.map(|v| {
        v.chars()
            .filter(|c| !matches!(c, ' ' | '\u{a0}' | '.' | '-'))
            .collect::<String>()
            .to_ascii_uppercase()
    })
    .filter(|v| !v.is_empty())
}

pub(crate) fn digits(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

fn vat_prefix(country: &str) -> &str {
    if country == "GR" { "EL" } else { country }
}

fn vat_number_fits(country: &str, number: &str) -> bool {
    let Some(n) = number
        .strip_prefix(vat_prefix(country))
        .filter(|_| is_eu(country))
    else {
        return false;
    };
    let shape = |p: &str| {
        p.len() == n.len()
            && p.bytes().zip(n.bytes()).all(|(p, b)| match p {
                b'9' => b.is_ascii_digit(),
                b'A' => b.is_ascii_uppercase(),
                b'*' => b.is_ascii_digit() || b.is_ascii_uppercase(),
                p => p == b,
            })
    };
    match country {
        "AT" => shape("U99999999"),
        "BG" => digits(n, 9, 10),
        "CY" => shape("99999999A"),
        "CZ" => digits(n, 8, 10),
        "DE" | "EE" | "GR" | "PT" => digits(n, 9, 9),
        "DK" | "FI" | "HU" | "LU" | "MT" | "SI" => digits(n, 8, 8),
        "ES" => shape("*9999999*"),
        "FR" => shape("**999999999"),
        "HR" | "IT" | "LV" => digits(n, 11, 11),
        "IE" => shape("9999999A") || shape("9999999AA") || shape("9*99999A"),
        "LT" => digits(n, 9, 9) || digits(n, 12, 12),
        "NL" => shape("999999999B99"),
        "BE" | "PL" | "SK" => digits(n, 10, 10),
        "RO" => digits(n, 2, 10),
        "SE" => digits(n, 12, 12),
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ViesStatus {
    Valid,
    Invalid,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ViesAnswer {
    pub status: ViesStatus,
    pub checked_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViesCheck {
    pub vat_number: String,
    #[serde(flatten)]
    pub answer: ViesAnswer,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum VatTreatment {
    #[default]
    Standard,
    IntraEuExempt,
}

impl VatTreatment {
    pub fn is_standard(&self) -> bool {
        *self == Self::Standard
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum VatReason {
    PrivateBuyer,
    SellerNotVatPayer,
    NoVatNumber,
    DomesticNumber,
    DomesticDelivery,
    PersonalPickup,
    DeliveryCountryUnconfirmed,
    VatNumberInvalid,
    ViesUnavailable,
    VatNumberConfirmed,
}

/// How a sale is taxed and why. An order keeps the decision it was placed with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct VatDecision {
    pub treatment: VatTreatment,
    pub reason: VatReason,
    /// The country whose VAT the prices carry. Missing without VAT, and on older orders.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
    /// The VIES answer the decision used; `null` when VIES was not asked.
    pub vies: Option<ViesAnswer>,
}

#[derive(Debug, Clone, Copy)]
pub struct Sale<'a> {
    pub seller: &'a TaxProfile,
    pub company: Option<&'a Company>,
    pub ship_to: &'a str,
    pub personal_pickup: bool,
    pub pickup_point: Option<ConfirmedCountry<'a>>,
}

pub type ConfirmedCountry<'a> = Option<&'a str>;

impl<'a> Sale<'a> {
    pub fn number_to_confirm(&self) -> Result<&'a str, VatReason> {
        let origin = self.seller.establishment_country.as_str();
        let company = self.company.ok_or(VatReason::PrivateBuyer)?;
        if !self.seller.vat_payer {
            return Err(VatReason::SellerNotVatPayer);
        }
        let number = company
            .vat_number
            .as_deref()
            .ok_or(VatReason::NoVatNumber)?;
        if company.country == origin {
            return Err(VatReason::DomesticNumber);
        }
        if self.ship_to == origin {
            return Err(VatReason::DomesticDelivery);
        }
        if self.personal_pickup {
            return Err(VatReason::PersonalPickup);
        }
        if self.pickup_point.is_some_and(|c| c != Some(self.ship_to)) {
            return Err(VatReason::DeliveryCountryUnconfirmed);
        }
        Ok(number)
    }

    pub fn decide(&self, check: Option<&ViesCheck>) -> VatDecision {
        let standard = |reason, vies| VatDecision {
            treatment: VatTreatment::Standard,
            reason,
            country: None,
            vies,
        };
        let number = match self.number_to_confirm() {
            Ok(n) => n,
            Err(reason) => return standard(reason, None),
        };
        let answer = check
            .filter(|c| c.vat_number == number)
            .map(|c| c.answer.clone());
        match answer.as_ref().map(|a| a.status) {
            Some(ViesStatus::Valid) => VatDecision {
                treatment: VatTreatment::IntraEuExempt,
                reason: VatReason::VatNumberConfirmed,
                country: None,
                vies: answer,
            },
            Some(ViesStatus::Invalid) => standard(VatReason::VatNumberInvalid, answer),
            Some(ViesStatus::Unavailable) | None => standard(VatReason::ViesUnavailable, answer),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tax::DistanceSalesMode;

    fn input(registration: &str, tax: &str, vat: &str) -> CompanyInput {
        let some = |v: &str| Some(v.to_owned());
        CompanyInput {
            registration_number: some(registration),
            tax_number: some(tax),
            vat_number: some(vat),
        }
    }

    fn refusal(country: &str, name: Option<&str>, i: &CompanyInput) -> &'static str {
        Company::new(country, name, i).unwrap_err().code()
    }

    #[test]
    fn the_numbers_fit_the_country() {
        let sk = Company::new(
            "SK",
            Some("Vzor"),
            &input("50 123 456", "2120123456", "sk 2120123456"),
        )
        .unwrap();
        assert_eq!(sk.registration_number.as_deref(), Some("50123456"));
        assert_eq!(sk.tax_number.as_deref(), Some("2120123456"));
        assert_eq!(sk.vat_number.as_deref(), Some("SK2120123456"));
        let cz = Company::new("CZ", Some("Vzor"), &input("12345678", " ", "")).unwrap();
        assert_eq!((cz.tax_number, cz.vat_number), (None, None));

        for (country, i, code) in [
            (
                "CZ",
                input("1234567", "", ""),
                "invalid_registration_number",
            ),
            (
                "SK",
                input("", "2120123456", ""),
                "invalid_registration_number",
            ),
            ("SK", input("50123456", "", ""), "invalid_tax_number"),
            (
                "CZ",
                input("12345678", "2120123456", ""),
                "invalid_tax_number",
            ),
            (
                "CZ",
                input("12345678", "", "SK2120123456"),
                "invalid_vat_number",
            ),
            (
                "CZ",
                input("12345678", "", "12345678"),
                "invalid_vat_number",
            ),
            ("DE", input("", "", "DE12345678"), "invalid_vat_number"),
            (
                "DE",
                input("", "", "DE123456789/../x"),
                "invalid_vat_number",
            ),
            ("CH", input("", "", "CH123456789"), "invalid_vat_number"),
        ] {
            assert_eq!(refusal(country, Some("Vzor"), &i), code, "{country} {i:?}");
        }
        assert_eq!(
            refusal("CZ", None, &input("12345678", "", "")),
            "company_name_required"
        );
    }

    #[test]
    fn every_eu_country_has_a_vat_number_format() {
        for (country, number) in [
            ("AT", "ATU12345678"),
            ("BE", "BE0123456789"),
            ("BG", "BG123456789"),
            ("CY", "CY12345678X"),
            ("CZ", "CZ12345678"),
            ("DE", "DE123456789"),
            ("DK", "DK12345678"),
            ("EE", "EE123456789"),
            ("ES", "ESX1234567X"),
            ("FI", "FI12345678"),
            ("FR", "FRXX123456789"),
            ("GR", "EL123456789"),
            ("HR", "HR12345678901"),
            ("HU", "HU12345678"),
            ("IE", "IE1234567WA"),
            ("IT", "IT12345678901"),
            ("LT", "LT123456789012"),
            ("LU", "LU12345678"),
            ("LV", "LV12345678901"),
            ("MT", "MT12345678"),
            ("NL", "NL123456789B01"),
            ("PL", "PL1234567890"),
            ("PT", "PT123456789"),
            ("RO", "RO12"),
            ("SE", "SE123456789001"),
            ("SI", "SI12345678"),
            ("SK", "SK1234567890"),
        ] {
            assert!(vat_number_fits(country, number), "{number}");
            assert!(
                !vat_number_fits(country, &format!("{number}00000000000")),
                "{number}"
            );
        }
    }

    #[test]
    fn only_a_confirmed_number_on_goods_sent_abroad_is_exempt() {
        let seller = TaxProfile {
            establishment_country: "CZ".into(),
            vat_payer: true,
            vat_id: Some("CZ12345678".into()),
            sk_ic_dph: None,
            distance_sales_mode: DistanceSalesMode::Destination,
            origin_threshold_confirmed_at: None,
            cash_rounding_in_vat_base: false,
            updated_at: Utc::now(),
        };
        let non_payer = TaxProfile {
            vat_payer: false,
            ..seller.clone()
        };
        let sk = Company::new(
            "SK",
            Some("Vzor"),
            &input("50123456", "2120123456", "SK2120123456"),
        )
        .unwrap();
        let cz = Company::new("CZ", Some("Vzor"), &input("12345678", "", "CZ12345678")).unwrap();
        let unregistered = Company {
            vat_number: None,
            ..sk.clone()
        };
        let sale = Sale {
            seller: &seller,
            company: Some(&sk),
            ship_to: "SK",
            personal_pickup: false,
            pickup_point: None,
        };
        let check = |status| ViesCheck {
            vat_number: "SK2120123456".into(),
            answer: ViesAnswer {
                status,
                checked_at: Utc::now(),
            },
        };
        let valid = check(ViesStatus::Valid);
        let other_number = ViesCheck {
            vat_number: "SK2120999999".into(),
            ..valid.clone()
        };

        let exempt = sale.decide(Some(&valid));
        assert_eq!(exempt.treatment, VatTreatment::IntraEuExempt);
        assert_eq!(exempt.vies, Some(valid.answer.clone()));
        assert_eq!(
            Sale {
                ship_to: "HU",
                ..sale
            }
            .decide(Some(&valid))
            .treatment,
            VatTreatment::IntraEuExempt
        );

        let invalid = check(ViesStatus::Invalid);
        let down = check(ViesStatus::Unavailable);
        for (sale, check, reason) in [
            (
                Sale {
                    company: None,
                    ..sale
                },
                &valid,
                VatReason::PrivateBuyer,
            ),
            (
                Sale {
                    seller: &non_payer,
                    ..sale
                },
                &valid,
                VatReason::SellerNotVatPayer,
            ),
            (
                Sale {
                    company: Some(&unregistered),
                    ..sale
                },
                &valid,
                VatReason::NoVatNumber,
            ),
            (
                Sale {
                    company: Some(&cz),
                    ..sale
                },
                &valid,
                VatReason::DomesticNumber,
            ),
            (
                Sale {
                    ship_to: "CZ",
                    ..sale
                },
                &valid,
                VatReason::DomesticDelivery,
            ),
            (
                Sale {
                    personal_pickup: true,
                    ..sale
                },
                &valid,
                VatReason::PersonalPickup,
            ),
            (
                Sale {
                    pickup_point: Some(Some("CZ")),
                    ..sale
                },
                &valid,
                VatReason::DeliveryCountryUnconfirmed,
            ),
            (
                Sale {
                    pickup_point: Some(None),
                    ..sale
                },
                &valid,
                VatReason::DeliveryCountryUnconfirmed,
            ),
            (sale, &invalid, VatReason::VatNumberInvalid),
            (sale, &down, VatReason::ViesUnavailable),
            (sale, &other_number, VatReason::ViesUnavailable),
        ] {
            let d = sale.decide(Some(check));
            assert_eq!((d.treatment, d.reason), (VatTreatment::Standard, reason));
        }
        assert_eq!(sale.decide(None).reason, VatReason::ViesUnavailable);
    }
}
