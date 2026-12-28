//! The public list of Balíkovna points of Česká pošta, <http://napostu.ceskaposta.cz/vystupy/balikovny.xml>.
//! The server has no HTTPS.

use quick_xml::Reader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;
use serde_json::Value;

use super::{PointKind, Record};
use crate::orders::PickupPoint;

pub(super) fn records(body: &[u8]) -> Option<Vec<Option<Record>>> {
    let mut reader = Reader::from_reader(body);
    let (mut buf, mut text) = (Vec::new(), String::new());
    let mut depth = 0_usize;
    let mut row = Row::default();
    let mut records = Vec::new();
    let mut is_list = false;
    loop {
        match reader.read_event_into(&mut buf).ok()? {
            Event::Start(tag) => {
                match tag.local_name().as_ref() {
                    b"zv" if depth == 0 => is_list = true,
                    b"row" => row = Row::default(),
                    b"den" => row.week.push(Vec::new()),
                    _ => {}
                }
                depth += 1;
                text.clear();
            }
            Event::Empty(tag) if tag.local_name().as_ref() == b"den" => row.week.push(Vec::new()),
            Event::Text(part) => text.push_str(&part.decode().ok()?),
            Event::GeneralRef(part) => match part.resolve_char_ref().ok()? {
                Some(c) => text.push(c),
                None => text.push_str(resolve_predefined_entity(&part.decode().ok()?)?),
            },
            Event::End(tag) => {
                depth = depth.checked_sub(1)?;
                let value = text.trim();
                match tag.local_name().as_ref() {
                    b"PSC" => value.clone_into(&mut row.id),
                    b"NAZEV" => value.clone_into(&mut row.name),
                    b"ADRESA" => value.clone_into(&mut row.address),
                    b"OBEC" => value.clone_into(&mut row.town),
                    b"TYP" => value.clone_into(&mut row.kind),
                    b"od" | b"do" => row.week.last_mut()?.push(value.to_owned()),
                    b"row" => records.push(std::mem::take(&mut row).record()),
                    _ => {}
                }
                text.clear();
            }
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    (is_list && depth == 0).then_some(records)
}

#[derive(Default)]
struct Row {
    /// A postcode of its own, by which a parcel finds the point.
    id: String,
    name: String,
    /// Street, part of the town (not always), postcode and town.
    address: String,
    town: String,
    kind: String,
    week: Vec<Vec<String>>,
}

impl Row {
    fn record(self) -> Option<Record> {
        let is_postcode = |s: &str| s.len() == 5 && s.bytes().all(|b| b.is_ascii_digit());
        let mut address = self.address.split(',').map(str::trim);
        let street = address.next()?.to_owned();
        let zip = address.find(|part| is_postcode(part))?.to_owned();
        is_postcode(&self.id).then(|| Record {
            place: PickupPoint {
                id: self.id,
                name: self.name,
                street,
                city: self.town,
                zip,
                country: "CZ".into(),
                takes_cash: Some(true),
            },
            kind: match self.kind.as_str() {
                "balíkovna-BOX" => PointKind::Box,
                _ => PointKind::Shop,
            },
            hours: self.week.into_iter().zip(1_u8..).map(day).collect(),
            takes_parcels: true,
        })
    }
}

/// The Post writes "all day" as 00:00 to 23:59.
fn day((times, day): (Vec<String>, u8)) -> Value {
    let times = times.into_iter().map(|t| match t.as_str() {
        "23:59" => Value::from("24:00"),
        _ => Value::from(t),
    });
    std::iter::once(Value::from(day)).chain(times).collect()
}
