//! What a move found and what it did, per part. Holds counts, names of products and order
//! numbers, never an address of a person.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::reader::Part;
use super::record::Note;

const EXAMPLES: usize = 5;
const MAX_TEXT: usize = 200;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Report {
    #[serde(default)]
    #[schema(required)]
    pub parts: Vec<PartReport>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PartReport {
    pub part: Part,
    /// How many there are, when the old shop says so.
    pub total: Option<u64>,
    /// Read so far.
    pub read: u32,
    /// Everything was read.
    pub complete: bool,
    /// Why the part could not be read to its end.
    pub error: Option<Note>,
    /// Will be (was) created here.
    pub created: u32,
    /// Exists here already, by its codes, e-mail or address, and keeps what it has here.
    pub adopted: u32,
    /// Came with an earlier run: only price, stock or the archive may change.
    pub known: u32,
    /// Changed by this run.
    pub updated: u32,
    /// Stays behind.
    pub left_out: u32,
    /// Products that will be (were) published.
    pub active: u32,
    /// Pictures to copy.
    pub pictures: u32,
    /// Names of the first ones.
    pub examples: Vec<String>,
    pub notes: Vec<NoteCount>,
    /// Orders: the sum of their totals per currency, in minor units.
    pub sums: BTreeMap<String, i64>,
    /// Orders: placed between.
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NoteCount {
    /// Stable snake_case, in the words of the admin there.
    pub code: String,
    pub count: u32,
    /// Where: a product's name, a number, a file and line.
    pub examples: Vec<String>,
}

impl PartReport {
    fn new(part: Part) -> Self {
        Self {
            part,
            total: None,
            read: 0,
            complete: false,
            error: None,
            created: 0,
            adopted: 0,
            known: 0,
            updated: 0,
            left_out: 0,
            active: 0,
            pictures: 0,
            examples: Vec::new(),
            notes: Vec::new(),
            sums: BTreeMap::new(),
            from: None,
            to: None,
        }
    }

    pub fn note(&mut self, code: &str, at: &str) {
        self.notes(code, 1, at);
    }

    pub fn notes(&mut self, code: &str, n: u32, at: &str) {
        if n == 0 {
            return;
        }
        let at = shown(at);
        match self.notes.iter_mut().find(|x| x.code == code) {
            Some(x) => {
                x.count = x.count.saturating_add(n);
                if x.examples.len() < EXAMPLES && !at.is_empty() && !x.examples.contains(&at) {
                    x.examples.push(at);
                }
            }
            None => self.notes.push(NoteCount {
                code: code.chars().take(64).collect(),
                count: n,
                examples: Some(at).filter(|a| !a.is_empty()).into_iter().collect(),
            }),
        }
    }

    pub fn example(&mut self, name: &str) {
        if self.examples.len() < EXAMPLES && !name.trim().is_empty() {
            self.examples.push(shown(name));
        }
    }

    pub fn note_count(&self, code: &str) -> u32 {
        self.notes
            .iter()
            .find(|n| n.code == code)
            .map_or(0, |n| n.count)
    }
}

/// A short example without an e-mail address in it.
fn shown(at: &str) -> String {
    at.split_whitespace()
        .map(|w| if w.contains('@') { "…" } else { w })
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_TEXT)
        .collect()
}

impl Report {
    pub fn part(&mut self, part: Part) -> &mut PartReport {
        let at = match self.parts.iter().position(|p| p.part == part) {
            Some(at) => at,
            None => {
                let at = self.parts.partition_point(|p| p.part < part);
                self.parts.insert(at, PartReport::new(part));
                at
            }
        };
        &mut self.parts[at]
    }

    pub fn get(&self, part: Part) -> Option<&PartReport> {
        self.parts.iter().find(|p| p.part == part)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_counted_and_name_nobody() {
        let mut report = Report::default();
        report.part(Part::Orders);
        let products = report.part(Part::Products);
        for n in 0..9 {
            products.note("no_price", &format!("Hrnek {n}"));
        }
        products.note("no_price", "mira@example.com");
        assert_eq!(products.note_count("no_price"), 10);
        assert_eq!(products.notes[0].examples.len(), 5);
        products.note("other", "ř. 4 mira@example.com");
        assert_eq!(products.notes[1].examples, ["ř. 4 …"]);
        let order: Vec<Part> = report.parts.iter().map(|p| p.part).collect();
        assert_eq!(order, [Part::Products, Part::Orders]);
    }
}
