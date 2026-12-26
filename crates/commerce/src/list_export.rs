use chrono::Utc;
use platform::Error;
use serde_json::{Value, json};

use crate::catalog::I18n;
use crate::invoicing::prague;
use crate::markets::invalid;
use crate::money::Locale;
use crate::portability::product_file::{CsvFormat, csv_writer};

pub const MAX_ROWS: usize = 50_000;
pub(crate) const BATCH: usize = 1000;
pub(crate) const FORMAT: CsvFormat = CsvFormat::Semicolon;

#[derive(Clone, Copy)]
pub(crate) struct Words {
    cs: &'static str,
    sk: &'static str,
    en: &'static str,
}

pub(crate) const fn words(cs: &'static str, sk: &'static str, en: &'static str) -> Words {
    Words { cs, sk, en }
}

impl Words {
    pub(crate) fn text(self, locale: Locale) -> &'static str {
        match locale {
            Locale::Cs => self.cs,
            Locale::Sk => self.sk,
            Locale::En => self.en,
        }
    }
}

pub(crate) const YES: Words = words("Ano", "Áno", "Yes");
pub(crate) const NO: Words = words("Ne", "Nie", "No");

pub(crate) fn yes_no(value: bool) -> Words {
    if value { YES } else { NO }
}

pub(crate) enum Cell<Row> {
    Value(fn(&Row) -> String),
    Word(fn(&Row) -> Result<Words, Error>),
}

impl<Row> Cell<Row> {
    fn text(&self, row: &Row, locale: Locale) -> Result<String, Error> {
        match self {
            Self::Value(value) => Ok(value(row)),
            Self::Word(word) => word(row).map(|words| words.text(locale).to_owned()),
        }
    }
}

pub(crate) type Column<Row> = (Words, Cell<Row>);

pub(crate) struct Sheet<Row: 'static> {
    columns: &'static [Column<Row>],
    locale: Locale,
    out: csv::Writer<Vec<u8>>,
    rows: usize,
}

fn internal(e: impl std::fmt::Display) -> Error {
    Error::Internal(format!("list export: {e}"))
}

impl<Row> Sheet<Row> {
    pub(crate) fn new(columns: &'static [Column<Row>], locale: Locale) -> Result<Self, Error> {
        let mut out = csv_writer(FORMAT);
        out.write_record(columns.iter().map(|(header, _)| header.text(locale)))
            .map_err(internal)?;
        Ok(Self {
            columns,
            locale,
            out,
            rows: 0,
        })
    }

    pub(crate) fn push(&mut self, row: &Row) -> Result<(), Error> {
        let cells = self.columns.iter().map(|(_, c)| c.text(row, self.locale));
        self.out
            .write_record(cells.collect::<Result<Vec<_>, _>>()?)
            .map_err(internal)?;
        self.rows += 1;
        Ok(())
    }

    pub(crate) fn summary(&self) -> Value {
        json!({ "rows": self.rows })
    }

    pub(crate) fn finish(self) -> Result<Vec<u8>, Error> {
        self.out.into_inner().map_err(internal)
    }
}

pub(crate) fn check_size(rows: i64) -> Result<(), Error> {
    if usize::try_from(rows).is_ok_and(|rows| rows <= MAX_ROWS) {
        return Ok(());
    }
    Err(invalid(
        "too_many_rows",
        format!("an export holds at most {MAX_ROWS} rows"),
    ))
}

pub(crate) fn dated(name: Words, locale: Locale) -> String {
    let today = prague::local(Utc::now()).date();
    format!("{}-{today}.csv", name.text(locale))
}

pub(crate) fn name_in(name: &I18n, locale: Locale) -> String {
    let shown = match locale {
        Locale::Cs => "cs",
        Locale::Sk => "sk",
        Locale::En => "en",
    };
    [shown, "cs", "sk", "en"]
        .iter()
        .find_map(|l| name.get(*l))
        .or_else(|| name.values().next())
        .cloned()
        .unwrap_or_default()
}
