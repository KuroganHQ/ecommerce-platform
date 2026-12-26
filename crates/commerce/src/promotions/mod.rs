//! Promotions (spec §6, §10.2): sales (automatic discounts in the effective price) and
//! coupons (cart-level codes). Stacking: at most one coupon plus the running sales.

pub mod coupons;
pub mod sales;

use chrono::{DateTime, Utc};

use crate::list_export::{Words, words};

/// Where a discount is in its life right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiscountState {
    /// It starts later.
    Scheduled,
    Running,
    Ended,
    /// A code that reached its number of uses.
    UsedUp,
}

impl DiscountState {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Running => "running",
            Self::Ended => "ended",
            Self::UsedUp => "used_up",
        }
    }

    fn of(
        starts_at: Option<DateTime<Utc>>,
        ends_at: Option<DateTime<Utc>>,
        used_up: bool,
        now: DateTime<Utc>,
    ) -> Self {
        if starts_at.is_some_and(|at| at > now) {
            Self::Scheduled
        } else if ends_at.is_some_and(|at| at <= now) {
            Self::Ended
        } else if used_up {
            Self::UsedUp
        } else {
            Self::Running
        }
    }

    fn words(self) -> Words {
        match self {
            Self::Scheduled => words("Naplánováno", "Naplánované", "Scheduled"),
            Self::Running => words("Běží", "Prebieha", "Active"),
            Self::Ended => words("Skončilo", "Skončilo", "Ended"),
            Self::UsedUp => words("Vyčerpáno", "Vyčerpané", "Used up"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, utoipa::ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DiscountKind {
    Percent,
    Fixed,
    FreeShipping,
}

impl DiscountKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Percent => "percent",
            Self::Fixed => "fixed",
            Self::FreeShipping => "free_shipping",
        }
    }

    fn words(self) -> Words {
        match self {
            Self::Percent => words("Procentní", "Percentuálna", "Percentage"),
            Self::Fixed => words("Pevná částka", "Pevná suma", "Fixed amount"),
            Self::FreeShipping => words("Doprava zdarma", "Doprava zadarmo", "Free shipping"),
        }
    }
}

fn percent(basis_points: u32) -> String {
    let text = format!("{},{:02}", basis_points / 100, basis_points % 100);
    text.trim_end_matches('0').trim_end_matches(',').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::list_export::tests::admin_says;

    #[test]
    fn a_percentage_has_no_needless_zeros() {
        assert_eq!(
            [percent(1000), percent(1250), percent(1005)],
            ["10", "12,5", "10,05"]
        );
    }

    #[test]
    fn the_files_say_what_the_admin_shows() {
        let states = [
            DiscountState::Scheduled,
            DiscountState::Running,
            DiscountState::Ended,
            DiscountState::UsedUp,
        ]
        .map(|s| ("sales", format!("state_{}", s.as_str()), s.words()));
        let kinds = [DiscountKind::Percent, DiscountKind::Fixed]
            .map(|k| ("sales", k.as_str().to_owned(), k.words()));
        let free = [(
            "coupons",
            "freeShipping".to_owned(),
            DiscountKind::FreeShipping.words(),
        )];
        admin_says(&[&states[..], &kinds[..], &free[..]].concat());
    }
}
