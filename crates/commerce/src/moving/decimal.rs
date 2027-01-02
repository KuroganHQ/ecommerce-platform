use std::fmt;

use serde::{Deserialize, Serialize};

use crate::money::{div_round_half_up, to_minor};

const MAX_SCALE: u32 = 12;
const MAX_DIGITS: usize = 18;

/// An exact decimal as the old shop wrote it: money in major units, weights, quantities, rates.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Decimal {
    units: i128,
    scale: u32,
}

impl Decimal {
    /// Plain digits with an optional sign and one decimal point; no exponent, no grouping.
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim();
        let (negative, digits) = match s.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, s),
        };
        let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
        let scale = u32::try_from(fraction.len()).ok()?;
        let all: String = [whole, fraction].concat();
        if whole.is_empty()
            || (digits.contains('.') && fraction.is_empty())
            || scale > MAX_SCALE
            || all.trim_start_matches('0').len() > MAX_DIGITS
            || !all.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let units: i128 = all.parse().ok()?;
        Some(Self {
            units: if negative { -units } else { units },
            scale,
        })
    }

    /// Like [`Self::parse`] for a file with a decimal comma and spaces between thousands.
    pub fn parse_comma(s: &str) -> Option<Self> {
        let plain: String = s.chars().filter(|c| !c.is_whitespace()).collect();
        if plain.contains(',') && plain.contains('.') {
            return None;
        }
        Self::parse(&plain.replace(',', "."))
    }

    /// The exact sum; `None` when it does not fit.
    pub fn plus(self, other: Self) -> Option<Self> {
        let scale = self.scale.max(other.scale);
        let at_scale = |d: Self| d.units.checked_mul(10i128.checked_pow(scale - d.scale)?);
        Self::shortest(at_scale(self)?.checked_add(at_scale(other)?)?, scale)
    }

    /// The exact product, such as kilograms times 1000; `None` when it does not fit.
    pub fn times(self, by: Self) -> Option<Self> {
        Self::shortest(self.units.checked_mul(by.units)?, self.scale + by.scale)
    }

    fn shortest(mut units: i128, mut scale: u32) -> Option<Self> {
        while scale > 0 && units % 10 == 0 {
            units /= 10;
            scale -= 1;
        }
        let digits = units.unsigned_abs().to_string().len();
        (scale <= MAX_SCALE && digits <= MAX_DIGITS).then_some(Self { units, scale })
    }

    /// In units of `10^-exponent`, rounded half up; money with the currency's exponent.
    pub fn minor(self, exponent: u32) -> Option<i64> {
        self.scaled(exponent, 1, 1)
    }

    /// A price without VAT raised by `percent`, multiplied once and rounded once.
    pub fn minor_with_vat(self, percent: Self, exponent: u32) -> Option<i64> {
        let hundred = 10i128.checked_pow(percent.scale)?.checked_mul(100)?;
        self.scaled(exponent, hundred.checked_add(percent.units)?, hundred)
    }

    fn scaled(self, exponent: u32, times: i128, over: i128) -> Option<i64> {
        let n = self
            .units
            .checked_mul(times)?
            .checked_mul(10i128.checked_pow(exponent)?)?;
        let d = over.checked_mul(10i128.checked_pow(self.scale)?)?;
        to_minor(div_round_half_up(n, d))
    }

    /// The value when it has no fraction (`6`, `6.00`).
    pub fn whole(self) -> Option<i64> {
        let one = 10i128.checked_pow(self.scale)?;
        (self.units % one == 0)
            .then(|| i64::try_from(self.units / one).ok())
            .flatten()
    }

    /// The exact difference; `None` when it does not fit.
    pub fn minus(self, other: Self) -> Option<Self> {
        self.plus(Self {
            units: -other.units,
            ..other
        })
    }

    pub fn is_zero(self) -> bool {
        self.units == 0
    }

    pub fn is_negative(self) -> bool {
        self.units < 0
    }

    pub fn abs(self) -> Self {
        Self {
            units: self.units.abs(),
            ..self
        }
    }
}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let sign = if self.units < 0 { "-" } else { "" };
        let scale = self.scale as usize;
        let digits = format!("{:0>1$}", self.units.unsigned_abs(), scale + 1);
        let (whole, fraction) = digits.split_at(digits.len() - scale);
        let point = if scale == 0 { "" } else { "." };
        write!(f, "{sign}{whole}{point}{fraction}")
    }
}

impl From<i32> for Decimal {
    fn from(n: i32) -> Self {
        Self {
            units: n.into(),
            scale: 0,
        }
    }
}

impl TryFrom<String> for Decimal {
    type Error = String;

    fn try_from(s: String) -> Result<Self, String> {
        Self::parse(&s).ok_or_else(|| format!("{s:?} is not a decimal number"))
    }
}

impl From<Decimal> for String {
    fn from(d: Decimal) -> Self {
        d.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dec(s: &str) -> Decimal {
        Decimal::parse(s).unwrap()
    }

    #[test]
    fn reads_and_writes_the_number_as_given() {
        for s in ["0", "290", "0.320", "-22.00", "12345678.99"] {
            assert_eq!(dec(s).to_string(), s);
        }
        for s in [
            "", "-", ".", "1.", ".5", "1e3", "1,5", "1 000", "--1", "NaN", "1.2.3",
        ] {
            assert_eq!(Decimal::parse(s), None, "{s:?}");
        }
        assert_eq!(Decimal::parse(&"9".repeat(40)), None);
    }

    #[test]
    fn reads_a_decimal_comma() {
        assert_eq!(Decimal::parse_comma("1 290,50"), Some(dec("1290.50")));
        assert_eq!(Decimal::parse_comma("1\u{a0}290"), Some(dec("1290")));
        assert_eq!(Decimal::parse_comma("1.290,50"), None);
    }

    #[test]
    fn rounds_money_once() {
        assert_eq!(dec("239.67").minor_with_vat(dec("21"), 2), Some(29000));
        assert_eq!(dec("0.005").minor(2), Some(1));
        assert_eq!(dec("1290.5").minor(0), Some(1291));
        assert_eq!(dec("100").minor_with_vat(dec("5.5"), 2), Some(10550));
    }

    #[test]
    fn adds_and_multiplies_exactly() {
        assert_eq!(dec("44.00").plus(dec("9.24")), Some(dec("53.24")));
        assert_eq!(dec("0.1").plus(dec("-0.10")), Some(dec("0")));
        assert_eq!(dec("0.320").times(dec("1000")), Some(dec("320")));
        assert_eq!(dec("2").times(dec("453.59237")), Some(dec("907.18474")));
        let big = dec("999999999999999999");
        assert_eq!((big.plus(big), big.times(big)), (None, None));
    }

    #[test]
    fn subtracts_exactly_and_starts_at_zero() {
        assert_eq!(dec("48.00").minus(dec("4.5")), Some(dec("43.5")));
        assert_eq!(Decimal::from(2).minus(Decimal::from(3)), Some(dec("-1")));
        assert!(Decimal::default().is_zero());
    }

    #[test]
    fn tells_a_whole_quantity_from_a_fraction() {
        assert_eq!(dec("6.000").whole(), Some(6));
        assert_eq!(dec("1.5").whole(), None);
    }
}
