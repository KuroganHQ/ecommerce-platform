//! Pages, posts and menus, the same from the WordPress API and from its export file.

use std::collections::{BTreeMap, HashMap};

use super::{filled, note, text};
use crate::moving::record::{
    At, Data, Menu, MenuItem, Note, Page, PageKind, Picture, Place, Record, SourceId, Target,
};

const MENU_DEPTH: usize = 8;

/// A page or a post of WordPress.
pub(super) struct Article {
    pub id: SourceId,
    pub kind: PageKind,
    pub status: String,
    pub title: String,
    pub slug: Option<String>,
    pub link: Option<String>,
    pub html: Option<String>,
    pub excerpt: Option<String>,
    pub date: Option<At>,
    pub image: Option<Picture>,
    pub has_password: bool,
}

fn has_shortcode(html: &str) -> bool {
    html.split('[').skip(1).any(|tail| {
        let name = tail.trim_start_matches('/');
        name.starts_with(|c: char| c.is_ascii_alphabetic())
            && tail.find(']').is_some_and(|end| !tail[..end].contains('<'))
    })
}

fn is_same_address(a: &str, b: &str) -> bool {
    let bare = |v: &str| {
        let v = v.split_once("://").map_or(v, |(_, rest)| rest);
        v.trim_start_matches("www.")
            .trim_end_matches('/')
            .to_lowercase()
    };
    bare(a) == bare(b)
}

impl Article {
    /// `own` are the pages WooCommerce builds itself: cart, checkout, account, shop.
    pub(super) fn record(self, home: &str, own: &[SourceId], locale: &str) -> Result<Record, Note> {
        let mut words = text(locale, &self.title, self.slug);
        let name = words.title.clone().unwrap_or_else(|| self.id.clone());
        let published = matches!(self.status.as_str(), "publish" | "future") && !self.has_password;
        let html = self.html.as_deref().and_then(filled);
        let of_the_shop = |html: &String| {
            let parts = ["cart", "checkout", "my_account", "my-account"];
            parts.iter().any(|part| {
                html.contains(&format!("[woocommerce_{part}"))
                    || html.contains(&format!("<!-- wp:woocommerce/{part} "))
            })
        };
        if own.contains(&self.id) || html.as_ref().is_some_and(of_the_shop) {
            return Err(note("page_of_the_shop", None, &name));
        }
        if self
            .link
            .as_deref()
            .is_some_and(|link| is_same_address(link, home))
        {
            return Err(note("home_page", None, &name));
        }
        if self.has_password && html.is_none() {
            return Err(note("page_with_password", None, &name));
        }
        let mut notes = Vec::new();
        if self.has_password {
            notes.push(note("page_with_password", None, &name));
        } else if self.status == "private" {
            notes.push(note("private_page", None, &name));
        }
        if html.as_deref().is_some_and(has_shortcode) {
            notes.push(note("shortcode", None, &name));
        }
        words.html = html;
        words.brief = self.excerpt.as_deref().and_then(filled);
        Ok(Record {
            id: self.id,
            old_urls: self
                .link
                .filter(|_| published && self.status == "publish")
                .into_iter()
                .collect(),
            notes,
            data: Data::Page(Page {
                kind: self.kind,
                texts: vec![words],
                published_at: self.date.filter(|_| published),
                image: self.image,
            }),
        })
    }
}

pub(super) struct Entry {
    pub id: SourceId,
    pub parent: Option<SourceId>,
    pub order: i64,
    pub label: String,
    /// `post_type`, `taxonomy` or `custom`.
    pub kind: String,
    /// `page`, `post`, `product`, `product_cat`, ...
    pub object: String,
    pub object_id: Option<SourceId>,
    pub url: String,
}

impl Entry {
    fn target(&self, home: &str, own: &[SourceId]) -> Target {
        let of = self.object_id.clone().filter(|id| !own.contains(id));
        match (self.kind.as_str(), self.object.as_str(), of) {
            ("post_type", "page" | "post", _) if is_same_address(&self.url, home) => Target::Home,
            ("post_type", "page" | "post", Some(id)) => Target::Page(id),
            ("post_type", "product", Some(id)) => Target::Product(id),
            ("taxonomy", "product_cat", Some(id)) => Target::Category(id),
            _ if is_same_address(&self.url, home) || self.url == "/" => Target::Home,
            _ => Target::Url(self.url.clone()),
        }
    }
}

pub(super) fn menu(
    id: SourceId,
    place: Place,
    mut entries: Vec<Entry>,
    (home, own, locale): (&str, &[SourceId], &str),
) -> Record {
    entries.sort_by_key(|e| e.order);
    let known: Vec<SourceId> = entries.iter().map(|e| e.id.clone()).collect();
    let mut below: HashMap<Option<SourceId>, Vec<Entry>> = HashMap::new();
    for entry in entries {
        let parent = entry.parent.clone().filter(|p| known.contains(p));
        below.entry(parent).or_default().push(entry);
    }
    fn items(
        below: &mut HashMap<Option<SourceId>, Vec<Entry>>,
        parent: Option<SourceId>,
        depth: usize,
        make: &impl Fn(&Entry) -> (BTreeMap<String, String>, Target),
    ) -> Vec<MenuItem> {
        if depth == 0 {
            return Vec::new();
        }
        let entries = below.remove(&parent).unwrap_or_default();
        entries
            .into_iter()
            .map(|entry| {
                let (labels, target) = make(&entry);
                MenuItem {
                    labels,
                    target,
                    children: items(below, Some(entry.id), depth - 1, make),
                }
            })
            .collect()
    }
    let make = |entry: &Entry| {
        let label = (locale.to_owned(), super::plain(&entry.label));
        (BTreeMap::from([label]), entry.target(home, own))
    };
    Record {
        id,
        old_urls: Vec::new(),
        notes: Vec::new(),
        data: Data::Menu(Menu {
            place,
            items: items(&mut below, None, MENU_DEPTH, &make),
        }),
    }
}

/// Where a menu belongs, from the name of the menu or of its place in the theme.
pub(super) fn place(name: &str) -> Option<Place> {
    let name = name.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| name.contains(w));
    if has(&[
        "foot", "bottom", "patič", "patic", "pätič", "pätic", "zápat", "zapat",
    ]) {
        Some(Place::Footer)
    } else if has(&["primary", "main", "header", "top", "hlavn", "menu-1"]) {
        Some(Place::Main)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shortcode_is_told_from_other_brackets() {
        for html in ["<p>[contact-form-7 id=\"5\"]</p>", "a [gallery] b"] {
            assert!(has_shortcode(html), "{html}");
        }
        for html in ["<p>[1] zdroj</p>", "nic", "[neuzavřeno <b>x</b>]"] {
            assert!(!has_shortcode(html), "{html}");
        }
    }
}
