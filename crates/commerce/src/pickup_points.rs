use std::time::Duration;

use platform::Error;

use crate::orders::PickupPoint;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PointKind {
    Shop,
    Box,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpeningHours {
    pub first_day: u8,
    pub last_day: u8,
    pub times: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListedPoint {
    pub place: PickupPoint,
    pub kind: PointKind,
    pub takes_cash: bool,
    pub hours: Vec<OpeningHours>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub total: usize,
    pub nearby: bool,
    pub points: Vec<ListedPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Known(ListedPoint),
    Gone,
    Unchecked,
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub renew_after: Duration,
    pub refuse_within: Duration,
    pub retry_after: Duration,
    pub timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            renew_after: Duration::from_secs(60 * 60),
            refuse_within: Duration::from_secs(10 * 60),
            retry_after: Duration::from_secs(60),
            timeout: Duration::from_secs(10),
        }
    }
}

pub struct PickupPoints;

impl PickupPoints {
    pub fn new(_http: &reqwest::Client, _url: &str, _timing: Timing) -> Self {
        Self
    }

    pub async fn search(&self, _country: &str, _query: &str) -> Result<Found, Error> {
        Err(Error::Unavailable("no list of pickup points yet".into()))
    }

    pub async fn find(&self, _country: &str, _id: &str) -> Lookup {
        Lookup::Unchecked
    }
}
