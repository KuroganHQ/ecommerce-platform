use serde::Deserialize;
use serde_json::Value;
use serde_json::value::RawValue;

use super::{PointKind, Record};
use crate::orders::PickupPoint;

pub(super) fn records(body: &[u8]) -> Option<Vec<Option<Record>>> {
    let file: File<'_> = serde_json::from_slice(body).ok()?;
    let listed = |item: &RawValue| Some(serde_json::from_str::<Listed>(item.get()).ok()?.record());
    Some(file.items.into_iter().map(listed).collect())
}

#[derive(Deserialize)]
struct File<'a> {
    #[serde(borrow)]
    items: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
struct Listed {
    id: String,
    name: String,
    contact: Contact,
    #[serde(default)]
    hours: Vec<Value>,
    features: Vec<String>,
    #[serde(rename = "type")]
    kind: Kind,
    #[serde(rename = "lockerSaturation")]
    saturation: Option<String>,
}

#[derive(Deserialize)]
struct Contact {
    #[serde(rename = "countryCode")]
    country: String,
    #[serde(rename = "postalCode")]
    zip: String,
    city: String,
    address: String,
}

#[derive(Deserialize)]
enum Kind {
    #[serde(rename = "parcel-shop")]
    Shop,
    #[serde(rename = "parcel-locker")]
    Box,
}

impl Listed {
    fn has(&self, feature: &str) -> bool {
        self.features.iter().any(|f| f == feature)
    }

    fn takes_parcels(&self) -> bool {
        self.has("delivery") && self.saturation.as_deref() != Some("outOfOrder")
    }
}

impl Listed {
    fn record(self) -> Record {
        Record {
            takes_parcels: self.takes_parcels(),
            place: PickupPoint {
                takes_cash: Some(self.has("acceptsCash")),
                id: self.id,
                name: self.name,
                street: self.contact.address,
                city: self.contact.city,
                zip: self.contact.zip.replace(' ', ""),
                country: self.contact.country,
            },
            kind: match self.kind {
                Kind::Shop => PointKind::Shop,
                Kind::Box => PointKind::Box,
            },
            hours: self.hours,
        }
    }
}
