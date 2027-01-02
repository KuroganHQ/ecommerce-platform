//! A file of the old shop in the private bucket, read in windows: a CSV with one header row or an
//! XML list of items. Only the window in hand is in memory, and a cursor names the next byte.

use std::collections::BTreeMap;

use encoding_rs::{Encoding, UTF_8, WINDOWS_1250};
use object_store::ObjectStoreExt;
use object_store::path::Path;
use platform::storage::Storage;
use quick_xml::Reader as XmlReader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::Event;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::reader::ReadError;
use super::record::Note;
use crate::search::lang::fold;

/// Largest file of a move.
pub const MAX_BYTES: u64 = 100 * 1024 * 1024;
/// How much of a file tells its format and columns.
pub const HEAD: u64 = 256 * 1024;
const WINDOW: u64 = 4 * 1024 * 1024;
const MAX_WINDOW: u64 = 64 * 1024 * 1024;
const MAX_COLUMNS: usize = 400;
const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    Csv,
    Xml,
}

/// Our field name to the file's column.
pub type Columns = BTreeMap<String, String>;

/// A file given to a move and what was recognized in it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct MoveFile {
    /// As the merchant's computer names it; absent for a file behind a link.
    pub name: Option<String>,
    /// Uploaded (or downloaded) and looked at.
    pub checked: bool,
    pub size: u64,
    pub format: Format,
    /// `UTF-8` or `windows-1250`.
    pub encoding: String,
    pub delimiter: String,
    /// The columns of the file, to match by hand what was not recognized.
    pub headers: Vec<String>,
    /// Recognized or chosen columns.
    pub columns: Columns,
    /// Required fields without a column. The run does not start before each has one.
    pub missing: Vec<String>,
}

impl MoveFile {
    pub fn expected(name: Option<String>, size: u64) -> Self {
        Self {
            name,
            checked: false,
            size,
            format: Format::Csv,
            encoding: UTF_8.name().into(),
            delimiter: ";".into(),
            headers: Vec::new(),
            columns: Columns::new(),
            missing: Vec::new(),
        }
    }

    fn decoder(&self) -> &'static Encoding {
        Encoding::for_label(self.encoding.as_bytes()).unwrap_or(UTF_8)
    }
}

/// A column a file kind understands, with the names it is known by.
#[derive(Debug, Clone, Copy)]
pub struct Column {
    pub name: &'static str,
    pub required: bool,
    /// Besides `name`; compared without case, accents, spaces and punctuation.
    pub also: &'static [&'static str],
}

pub const fn column(name: &'static str, also: &'static [&'static str]) -> Column {
    Column {
        name,
        required: false,
        also,
    }
}

pub const fn required(name: &'static str, also: &'static [&'static str]) -> Column {
    Column {
        name,
        required: true,
        also,
    }
}

fn plain(header: &str) -> String {
    fold(header)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

pub fn note(code: &str, at: impl Into<String>) -> Note {
    Note {
        code: code.into(),
        field: None,
        at: at.into(),
    }
}

/// Recognizes a file by its first bytes. `chosen` columns win over recognized ones; an empty
/// one leaves the field out.
pub fn inspect(
    head: &[u8],
    file: &MoveFile,
    columns: &[Column],
    xml: bool,
    chosen: &Columns,
) -> Result<MoveFile, Note> {
    let refused = |code: &str| note(code, file.name.clone().unwrap_or_default());
    let body = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(head);
    if body.starts_with(b"PK") || body.starts_with(b"\xD0\xCF\x11\xE0") {
        return Err(refused("file_is_spreadsheet"));
    }
    let start = String::from_utf8_lossy(&body[..body.len().min(512)]).to_lowercase();
    let start = start.trim_start();
    if start.is_empty() {
        return Err(refused("file_is_empty"));
    }
    if start.starts_with("<!doctype html") || start.starts_with("<html") {
        return Err(refused("file_is_web_page"));
    }
    let mut found = MoveFile {
        checked: true,
        ..file.clone()
    };
    if start.starts_with('<') {
        if !xml {
            return Err(refused("file_must_be_csv"));
        }
        found.format = Format::Xml;
        let declared = start
            .split_once("encoding=")
            .and_then(|(_, rest)| rest.get(1..)?.split(['"', '\'']).next());
        found.encoding = declared
            .and_then(|d| Encoding::for_label(d.as_bytes()))
            .unwrap_or(UTF_8)
            .name()
            .into();
        (found.headers, found.columns, found.missing) = Default::default();
        return Ok(found);
    }
    found.format = Format::Csv;
    let utf8 = match std::str::from_utf8(body) {
        Ok(_) => true,
        // The head may end inside a character.
        Err(e) => e.error_len().is_none(),
    };
    found.encoding = if utf8 { UTF_8 } else { WINDOWS_1250 }.name().into();
    let delimiter = delimiter(body);
    found.delimiter = char::from(delimiter).to_string();
    let first = csv_reader(body, delimiter)
        .byte_records()
        .next()
        .and_then(Result::ok)
        .ok_or_else(|| refused("file_has_no_header"))?;
    let headers: Vec<String> = first
        .iter()
        .map(|h| text(h, found.decoder()).trim().to_owned())
        .collect();
    if headers.len() > MAX_COLUMNS || headers.iter().all(String::is_empty) {
        return Err(refused("file_has_no_header"));
    }
    found.columns = Columns::new();
    found.missing = Vec::new();
    for c in columns {
        let known = match chosen.get(c.name) {
            Some(wanted) => headers.iter().find(|h| *h == wanted.trim()),
            None => std::iter::once(&c.name)
                .chain(c.also)
                .find_map(|name| headers.iter().find(|h| plain(h) == plain(name))),
        };
        match known.filter(|h| !h.is_empty()) {
            Some(header) => {
                found.columns.insert(c.name.into(), header.clone());
            }
            None if c.required => found.missing.push(c.name.into()),
            None => {}
        }
    }
    found.headers = headers;
    Ok(found)
}

fn delimiter(bytes: &[u8]) -> u8 {
    let first = bytes.split(|b| *b == b'\n').next().unwrap_or_default();
    let count = |c: u8| first.iter().filter(|b| **b == c).count();
    b",\t;"
        .iter()
        .copied()
        .max_by_key(|c| count(*c))
        .unwrap_or(b';')
}

fn csv_reader(bytes: &[u8], delimiter: u8) -> csv::Reader<&[u8]> {
    csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(bytes)
}

fn text(bytes: &[u8], encoding: &'static Encoding) -> String {
    encoding.decode_without_bom_handling(bytes).0.into_owned()
}

/// A data row: cells by header.
#[derive(Debug, Clone, Default)]
pub struct Row {
    /// 1-based line of the file, where a text editor finds it.
    pub line: u64,
    start: u64,
    cells: Vec<String>,
}

pub struct Table<'a> {
    pub file: &'a MoveFile,
}

impl Table<'_> {
    /// The trimmed cell of one of our fields; `None` when empty or without a column.
    pub fn get<'r>(&self, row: &'r Row, field: &str) -> Option<&'r str> {
        self.cell(row, self.file.columns.get(field)?)
    }

    pub fn cell<'r>(&self, row: &'r Row, header: &str) -> Option<&'r str> {
        let at = self.file.headers.iter().position(|h| h == header)?;
        row.cells
            .get(at)
            .map(|c| c.trim())
            .filter(|c| !c.is_empty())
    }

    /// Headers that start with `prefix` (`variant:`) and the rest of their names.
    pub fn family<'t>(&'t self, prefix: &'t str) -> impl Iterator<Item = (&'t str, &'t str)> {
        self.file.headers.iter().filter_map(move |h| {
            let head = h.get(..prefix.len())?;
            head.eq_ignore_ascii_case(prefix)
                .then(|| (h.as_str(), h[prefix.len()..].trim()))
        })
    }
}

/// Where a file lies.
pub struct Stored<'a> {
    pub storage: &'a Storage,
    pub key: Path,
    pub file: &'a MoveFile,
}

pub struct Part<T> {
    pub items: Vec<T>,
    pub next: Option<String>,
}

fn place(cursor: Option<&str>) -> Result<(u64, u64), ReadError> {
    let Some(cursor) = cursor else {
        return Ok((0, 1));
    };
    cursor
        .split_once(':')
        .and_then(|(at, line)| Some((at.parse().ok()?, line.parse().ok()?)))
        .ok_or_else(|| ReadError::Invalid(note("bad_cursor", cursor)))
}

impl Stored<'_> {
    async fn window(&self, from: u64, len: u64) -> Result<Vec<u8>, ReadError> {
        let to = (from + len).min(self.file.size);
        if from >= to {
            return Ok(Vec::new());
        }
        let bytes = self.storage.private.get_range(&self.key, from..to).await;
        Ok(bytes.map_err(platform::Error::from)?.to_vec())
    }

    /// Up to `max` groups of neighbouring rows that `same` holds together, each complete.
    pub async fn groups(
        &self,
        cursor: Option<&str>,
        max: usize,
        same: impl Fn(&Table<'_>, &Row, &Row) -> bool,
    ) -> Result<Part<Vec<Row>>, ReadError> {
        let (from, line) = place(cursor)?;
        let table = Table { file: self.file };
        let mut len = WINDOW;
        loop {
            let bytes = self.window(from, len).await?;
            let last = from + bytes.len() as u64 >= self.file.size;
            let mut rows = self.rows(&bytes, from, line)?;
            if !last {
                // Cut by the window.
                rows.pop();
            }
            let mut groups: Vec<Vec<Row>> = Vec::new();
            let mut next = None;
            for row in rows {
                let last = groups.last().and_then(|g| g.last());
                let joins = last.is_some_and(|r| same(&table, r, &row));
                if !joins && groups.len() == max {
                    next = Some(format!("{}:{}", row.start, row.line));
                    break;
                }
                match groups.last_mut().filter(|_| joins) {
                    Some(group) => group.push(row),
                    None => groups.push(vec![row]),
                }
            }
            // The last group may go on behind the window.
            if next.is_none() && !last {
                if groups.len() > 1 {
                    let open = groups.pop();
                    next = open.and_then(|g| Some(format!("{}:{}", g.first()?.start, g[0].line)));
                } else if len >= MAX_WINDOW {
                    return Err(ReadError::Invalid(note("row_too_long", line.to_string())));
                } else {
                    len *= 4;
                    continue;
                }
            }
            return Ok(Part {
                items: groups,
                next,
            });
        }
    }

    /// Every row of a file that has to be seen as a whole (a tree, a set of redirects).
    pub async fn all(&self) -> Result<Vec<Row>, ReadError> {
        if self.file.size > MAX_WINDOW {
            return Err(ReadError::Invalid(note("file_too_large", "")));
        }
        let bytes = self.window(0, self.file.size).await?;
        self.rows(&bytes, 0, 1)
    }

    fn rows(&self, bytes: &[u8], from: u64, line: u64) -> Result<Vec<Row>, ReadError> {
        let bom = if from == 0 && bytes.starts_with(b"\xEF\xBB\xBF") {
            3
        } else {
            0
        };
        let delimiter = self.file.delimiter.bytes().next().unwrap_or(b';');
        let encoding = self.file.decoder();
        let mut reader = csv_reader(&bytes[bom..], delimiter);
        let mut rows = Vec::new();
        let mut record = csv::ByteRecord::new();
        let mut first = from == 0;
        loop {
            let more = reader.read_byte_record(&mut record);
            if !more.map_err(|_| ReadError::Invalid(note("row_unreadable", line.to_string())))? {
                return Ok(rows);
            }
            if std::mem::take(&mut first) || record.iter().all(|c| c.trim_ascii().is_empty()) {
                continue;
            }
            let at = record.position().map_or((0, 1), |p| (p.byte(), p.line()));
            rows.push(Row {
                line: line + at.1 - 1,
                start: from + bom as u64 + at.0,
                cells: record.iter().map(|c| text(c, encoding)).collect(),
            });
        }
    }

    /// Up to `max` elements called `name`, each parsed on its own.
    pub async fn elements(
        &self,
        cursor: Option<&str>,
        max: usize,
        name: &str,
    ) -> Result<Part<Element>, ReadError> {
        let (from, done) = place(cursor)?;
        let (open, close) = (format!("<{name}"), format!("</{name}>"));
        let mut len = WINDOW;
        loop {
            let bytes = self.window(from, len).await?;
            let last = from + bytes.len() as u64 >= self.file.size;
            let mut items = Vec::new();
            let mut at = 0;
            let mut more = false;
            while let Some(start) = find(&bytes[at..], open.as_bytes()).map(|n| at + n) {
                if items.len() == max {
                    more = true;
                    break;
                }
                let Some(end) = find(&bytes[start..], close.as_bytes()) else {
                    if last {
                        return Err(ReadError::Invalid(note("file_is_cut", "")));
                    }
                    more = true;
                    break;
                };
                let end = start + end + close.len();
                let number = done + items.len() as u64;
                let xml = text(&bytes[start..end], self.file.decoder());
                let element = element(&xml)
                    .map_err(|_| ReadError::Invalid(note("file_is_not_xml", number.to_string())))?;
                items.push(element);
                at = end;
            }
            if items.is_empty() && !last {
                if len >= MAX_WINDOW {
                    return Err(ReadError::Invalid(note("row_too_long", done.to_string())));
                }
                len *= 4;
                continue;
            }
            let count = items.len() as u64;
            let next = (more || !last).then(|| format!("{}:{}", from + at as u64, done + count));
            return Ok(Part { items, next });
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// An XML element with its words and children. DTD entities are never expanded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub text: String,
    pub children: Vec<Element>,
}

impl Element {
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn all<'e>(&'e self, name: &'e str) -> impl Iterator<Item = &'e Element> {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// The trimmed words of a child, `None` when it is empty or missing.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.child(name)
            .map(Element::words)
            .filter(|t| !t.is_empty())
    }

    pub fn words(&self) -> &str {
        self.text.trim()
    }
}

fn element(xml: &str) -> Result<Element, quick_xml::Error> {
    let mut reader = XmlReader::from_str(xml);
    let mut open: Vec<Element> = vec![Element::default()];
    let name = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
    loop {
        let event = reader.read_event()?;
        match event {
            Event::Start(ref e) | Event::Empty(ref e) => {
                let started = Element {
                    name: name(e.name().as_ref()),
                    attributes: e
                        .attributes()
                        .flatten()
                        .map(|a| {
                            let raw = String::from_utf8_lossy(&a.value).into_owned();
                            let value = quick_xml::escape::unescape(&raw)
                                .map_or(raw.clone(), std::borrow::Cow::into_owned);
                            (name(a.key.as_ref()), value)
                        })
                        .collect(),
                    ..Element::default()
                };
                if matches!(event, Event::Start(_)) && open.len() < MAX_DEPTH {
                    open.push(started);
                } else if let Some(parent) = open.last_mut() {
                    parent.children.push(started);
                }
            }
            Event::End(_) => {
                if let Some(done) = open.pop()
                    && let Some(parent) = open.last_mut()
                {
                    parent.children.push(done);
                }
                if open.len() <= 1 {
                    break;
                }
            }
            Event::Text(t) => {
                if let Some(e) = open.last_mut() {
                    e.text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Event::CData(t) => {
                if let Some(e) = open.last_mut() {
                    e.text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Event::GeneralRef(r) => {
                if let Some(e) = open.last_mut() {
                    match r.resolve_char_ref() {
                        Ok(Some(c)) => e.text.push(c),
                        _ => {
                            let named = String::from_utf8_lossy(&r).into_owned();
                            e.text
                                .push_str(resolve_predefined_entity(&named).unwrap_or_default());
                        }
                    }
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(open
        .pop()
        .and_then(|mut root| root.children.pop())
        .unwrap_or_default())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    const COLUMNS: &[Column] = &[
        required("code", &["Číslo objednávky"]),
        required("date", &[]),
        column("email", &["E-mail"]),
    ];

    fn look(bytes: &[u8], chosen: &[(&str, &str)]) -> Result<MoveFile, Note> {
        let chosen = chosen
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        let file = MoveFile::expected(Some("objednavky.csv".into()), bytes.len() as u64);
        inspect(bytes, &file, COLUMNS, false, &chosen)
    }

    #[test]
    fn columns_are_recognized_or_asked_for() {
        let f = look("\u{feff}číslo  objednávky;E-MAIL;Kdy\n".as_bytes(), &[]).unwrap();
        assert_eq!(f.columns["code"], "číslo  objednávky");
        assert_eq!(f.columns["email"], "E-MAIL");
        assert_eq!(f.missing, ["date"]);
        let (cp1250, _, _) = WINDOWS_1250.encode("Číslo objednávky;Kdy\nA;B\n");
        let f = look(&cp1250, &[("date", "Kdy")]).unwrap();
        assert_eq!((f.encoding.as_str(), f.missing.len()), ("windows-1250", 0));
        assert_eq!(f.headers, ["Číslo objednávky", "Kdy"]);
        let f = look(b"code;date\n", &[("code", "")]).unwrap();
        assert_eq!(f.missing, ["code"], "a required field cannot be left out");
    }

    #[test]
    fn files_of_another_kind_are_named() {
        let code = |bytes: &[u8]| look(bytes, &[]).unwrap_err().code;
        assert_eq!(code(b"PK\x03\x04"), "file_is_spreadsheet");
        assert_eq!(code(b"  <!DOCTYPE html><html>"), "file_is_web_page");
        assert_eq!(code(b"<?xml version=\"1.0\"?><SHOP/>"), "file_must_be_csv");
        assert_eq!(code(b"\n"), "file_is_empty");
    }

    async fn stored(bytes: Vec<u8>, file: &MoveFile) -> (Storage, Path) {
        let storage = testkit::memory_storage();
        let key = Path::from("moves/t/m/files/x");
        let _ = file;
        storage.private.put(&key, bytes.into()).await.unwrap();
        (storage, key)
    }

    #[tokio::test]
    async fn groups_stay_whole_across_turns_and_windows() {
        let mut csv = String::from("code;date;text\n");
        for order in 0..300 {
            for line in 0..3 {
                let long = "x".repeat(6_000);
                csv.push_str(&format!("{order};{line};\"{long}\nnext\"\n"));
            }
        }
        let bytes = csv.into_bytes();
        let file = look(&bytes[..1000], &[]).unwrap();
        let file = MoveFile {
            size: bytes.len() as u64,
            ..file
        };
        assert!(file.size > WINDOW);
        let (storage, key) = stored(bytes, &file).await;
        let stored = Stored {
            storage: &storage,
            key,
            file: &file,
        };
        let table = Table { file: &file };
        let mut cursor = None;
        let mut seen = Vec::new();
        loop {
            let part = stored
                .groups(cursor.as_deref(), 70, |t, a, b| {
                    t.get(a, "code") == t.get(b, "code")
                })
                .await
                .unwrap();
            for g in &part.items {
                assert_eq!(g.len(), 3);
                let code = table.get(&g[0], "code").unwrap().to_owned();
                // Two lines per row: the header is line 1.
                assert_eq!(g[0].line, 2 + code.parse::<u64>().unwrap() * 6);
                seen.push(code);
            }
            cursor = part.next;
            if cursor.is_none() {
                break;
            }
        }
        let all: Vec<String> = (0..300).map(|n| n.to_string()).collect();
        assert_eq!(seen, all);
    }

    #[tokio::test]
    async fn elements_are_read_one_by_one() {
        let xml = r#"<?xml version="1.0"?><!DOCTYPE SHOP [<!ENTITY x SYSTEM "file:///etc/passwd">]>
            <SHOP><ITEM><NAME>A &amp; B&#33;&x;</NAME><I d="1 &lt; 2"><![CDATA[<p>x</p>]]></I></ITEM>
            <ITEM><NAME>C</NAME></ITEM></SHOP>"#;
        let file = MoveFile {
            format: Format::Xml,
            ..MoveFile::expected(None, xml.len() as u64)
        };
        let (storage, key) = stored(xml.as_bytes().to_vec(), &file).await;
        let stored = Stored {
            storage: &storage,
            key,
            file: &file,
        };
        let first = stored.elements(None, 1, "ITEM").await.unwrap();
        assert_eq!(first.items[0].get("NAME"), Some("A & B!"));
        let image = first.items[0].child("I").unwrap();
        assert_eq!(image.words(), "<p>x</p>");
        assert_eq!(image.attributes, [("d".to_owned(), "1 < 2".to_owned())]);
        let rest = stored
            .elements(first.next.as_deref(), 5, "ITEM")
            .await
            .unwrap();
        assert_eq!(rest.items[0].get("NAME"), Some("C"));
        assert_eq!(rest.next, None);
    }
}
