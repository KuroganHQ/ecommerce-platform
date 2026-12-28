//! The public list of Balíkovna points of Česká pošta, "Seznam Balíkoven – uložení balíků" on
//! <https://www.balikovna.cz/cs/ke-stazeni>.

use std::io::{Cursor, Read};

use csv::ByteRecord;
use encoding_rs::WINDOWS_1250;

use super::{PointKind, Record};
use crate::orders::PickupPoint;

const MAX_UNPACKED: u64 = 32 * 1024 * 1024;
const COLUMNS: [&[u8]; 4] = [b"PSC", b"NAZEV", b"ADRESA", b"TYP"];
const HOURS: usize = 7 * 3 * 2;

pub(super) fn records(body: &[u8]) -> Option<Vec<Option<Record>>> {
    let mut zip = zip::ZipArchive::new(Cursor::new(body)).ok()?;
    let mut list = Vec::new();
    let file = zip.by_index(0).ok()?;
    file.take(MAX_UNPACKED + 1).read_to_end(&mut list).ok()?;
    if list.len() as u64 > MAX_UNPACKED {
        return None;
    }
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(b';')
        .from_reader(list.as_slice());
    if !reader.byte_headers().ok()?.iter().take(4).eq(COLUMNS) {
        return None;
    }
    let rows = reader.byte_records();
    Some(rows.map(|row| record(&row.ok()?)).collect())
}

fn record(row: &ByteRecord) -> Option<Record> {
    let text = |at: usize| {
        let (text, _, _) = WINDOWS_1250.decode(row.get(at)?);
        Some(text.trim().to_owned())
    };
    let is_postcode = |s: &str| s.len() == 5 && s.bytes().all(|b| b.is_ascii_digit());
    let (id, address, kind) = (text(0)?, text(2)?, text(3)?);
    let parts: Vec<&str> = address.split(',').map(str::trim).collect();
    let at = parts.iter().position(|part| is_postcode(part))?;
    let (zip, city) = (parts[at], *parts.get(at + 1)?);
    let street = if at == 0 { city } else { parts[0] };
    let opens = row.iter().skip(COLUMNS.len()).take(HOURS);
    let opens = opens.into_iter().any(|time| !time.is_empty());
    is_postcode(&id).then(|| Record {
        place: PickupPoint {
            id,
            name: text(1).unwrap_or_default(),
            street: street.to_owned(),
            city: city.to_owned(),
            zip: zip.to_owned(),
            country: "CZ".into(),
            takes_cash: Some(true),
        },
        kind: match kind.as_str() {
            "balíkovna-BOX" => PointKind::Box,
            _ => PointKind::Shop,
        },
        hours: Vec::new(),
        takes_parcels: opens && !kind.is_empty(),
    })
}
