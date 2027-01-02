//! The export file of WordPress (WXR): RSS with fields of its own. quick-xml expands no
//! entities of a DTD and fetches nothing.

use std::collections::HashMap;

use chrono::NaiveDateTime;
use quick_xml::Reader;
use quick_xml::escape::resolve_predefined_entity;
use quick_xml::events::{BytesStart, Event};
use serde_json::{Value, json};

use super::content::{self, Article, Entry};
use super::{filled, shop};
use crate::moving::reader::ReadError;
use crate::moving::record::{At, Note, PageKind, Picture, Place, Record, SourceId};
use crate::moving::tabular::note;
use crate::portability::woocommerce::paragraphs;

const MAX_DEPTH: usize = 32;

#[derive(Default)]
struct Item {
    fields: HashMap<String, String>,
    meta: HashMap<String, String>,
    menu: Option<String>,
}

impl Item {
    fn get(&self, field: &str) -> Option<String> {
        self.fields.get(field).and_then(|v| filled(v))
    }

    fn meta(&self, key: &str) -> Option<String> {
        self.meta.get(key).and_then(|v| filled(v))
    }

    fn id(&self) -> Option<SourceId> {
        self.get("wp:post_id").filter(|id| id != "0")
    }

    /// Zeros stand for a draft that has no date yet.
    fn date(&self) -> Option<At> {
        let s = self.get("wp:post_date_gmt")?;
        let t = NaiveDateTime::parse_from_str(&s, "%Y-%m-%d %H:%M:%S").ok()?;
        Some(t.and_utc())
    }
}

pub(super) struct Published {
    pub slug: Option<String>,
    pub link: Option<String>,
}

#[derive(Default)]
pub(super) struct Content {
    pub pages: Vec<Result<Record, Note>>,
    pub menus: Vec<Result<Record, Note>>,
    pub products: HashMap<SourceId, Published>,
    pub categories: Vec<Result<Record, Note>>,
}

fn unreadable(position: u64) -> ReadError {
    ReadError::Invalid(note("file_unreadable", format!("byte {position}")))
}

/// WordPress that runs out of time still hands over the file, without its end.
fn cut_off() -> ReadError {
    ReadError::Invalid(note("file_is_cut", ""))
}

fn menu_of(e: &BytesStart<'_>) -> Option<String> {
    let of = |name: &str| {
        let found = e.try_get_attribute(name).ok()??;
        Some(String::from_utf8_lossy(&found.value).into_owned())
    };
    (of("domain")? == "nav_menu").then(|| of("nicename"))?
}

fn items(bytes: &[u8], mut f: impl FnMut(&str, Item)) -> Result<(), ReadError> {
    let mut reader = Reader::from_reader(bytes);
    reader.config_mut().expand_empty_elements = true;
    let mut path: Vec<String> = Vec::new();
    let mut words = String::new();
    let mut item = Item::default();
    let mut key = String::new();
    loop {
        let at = reader.buffer_position();
        let event = reader.read_event().map_err(|e| match e {
            quick_xml::Error::Syntax(_) => cut_off(),
            _ => unreadable(at),
        })?;
        match event {
            Event::Start(e) => {
                if path.len() == MAX_DEPTH {
                    return Err(unreadable(at));
                }
                let name = String::from_utf8_lossy(e.name().as_ref()).into_owned();
                if path.len() == 2 {
                    item = Item::default();
                }
                if path.len() == 3 && name == "category" {
                    item.menu = menu_of(&e).or(item.menu);
                }
                path.push(name);
                words.clear();
            }
            Event::End(_) => {
                let name = path.pop().unwrap_or_default();
                let text = std::mem::take(&mut words);
                match path.len() {
                    0 | 1 => {}
                    2 => {
                        item.fields.insert(String::new(), text);
                        f(&name, std::mem::take(&mut item));
                    }
                    3 => {
                        item.fields.entry(name).or_insert(text);
                    }
                    _ if path[3] != "wp:postmeta" => {}
                    _ if name == "wp:meta_key" => key = text,
                    _ if name == "wp:meta_value" => {
                        item.meta.insert(std::mem::take(&mut key), text);
                    }
                    _ => {}
                }
            }
            Event::Text(t) => words.push_str(&t.decode().map_err(|_| unreadable(at))?),
            Event::CData(t) => words.push_str(&t.decode().map_err(|_| unreadable(at))?),
            Event::GeneralRef(r) => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    words.push(c);
                } else if let Ok(name) = r.decode()
                    && let Some(known) = resolve_predefined_entity(&name)
                {
                    words.push_str(known);
                }
            }
            Event::Eof if path.is_empty() => return Ok(()),
            Event::Eof => return Err(cut_off()),
            _ => {}
        }
    }
}

pub(super) fn read(bytes: &[u8], locale: &str) -> Result<Content, ReadError> {
    let (mut home, mut is_wordpress) = (String::new(), false);
    let mut names: HashMap<SourceId, String> = HashMap::new();
    let mut menus: Vec<(String, SourceId, String)> = Vec::new();
    let mut pictures: HashMap<SourceId, Picture> = HashMap::new();
    let mut articles: Vec<Item> = Vec::new();
    let mut entries: Vec<Item> = Vec::new();
    let mut terms: Vec<Item> = Vec::new();
    let mut content = Content::default();
    items(bytes, |element, item| match element {
        "link" => home = item.get("").unwrap_or_default(),
        "wp:wxr_version" => is_wordpress = true,
        "wp:term" => {
            let (id, name) = (item.get("wp:term_id"), item.get("wp:term_name"));
            if let (Some(id), Some(name)) = (id, name) {
                if item.get("wp:term_taxonomy").as_deref() == Some("nav_menu") {
                    menus.push((item.get("wp:term_slug").unwrap_or_default(), id, name));
                } else {
                    if item.get("wp:term_taxonomy").as_deref() == Some("product_cat") {
                        terms.push(item);
                    }
                    names.insert(id, name);
                }
            }
        }
        "item" => {
            let Some(id) = item.id() else { return };
            if matches!(
                item.get("wp:status").as_deref(),
                Some("trash" | "auto-draft")
            ) {
                return;
            }
            let kind = item.get("wp:post_type").unwrap_or_default();
            match kind.as_str() {
                "attachment" => {
                    if let Some(url) = item.get("wp:attachment_url") {
                        let alt = item.meta("_wp_attachment_image_alt");
                        pictures.insert(id, Picture { url, alt });
                    }
                }
                "nav_menu_item" => entries.push(item),
                "page" | "post" | "product" => {
                    names.insert(id.clone(), item.get("title").unwrap_or_default());
                    if kind == "product" {
                        let is_public = item.get("wp:status").as_deref() == Some("publish");
                        let published = Published {
                            slug: item.get("wp:post_name"),
                            link: item.get("link").filter(|_| is_public),
                        };
                        content.products.insert(id, published);
                    } else {
                        articles.push(item);
                    }
                }
                _ => {}
            }
        }
        _ => {}
    })?;
    if !is_wordpress {
        return Err(ReadError::Invalid(note("file_not_wordpress", "")));
    }
    content.categories = categories(&terms, locale);
    for item in &articles {
        let Some(id) = item.id() else { continue };
        let is_page = item.get("wp:post_type").as_deref() == Some("page");
        let article = Article {
            id,
            kind: if is_page {
                PageKind::Page
            } else {
                PageKind::BlogPost
            },
            status: item.get("wp:status").unwrap_or_default(),
            title: item.get("title").unwrap_or_default(),
            slug: item.get("wp:post_name"),
            link: item.get("link"),
            html: item.get("content:encoded").map(|html| paragraphs(&html)),
            excerpt: item.get("excerpt:encoded"),
            date: item.date(),
            image: item
                .meta("_thumbnail_id")
                .and_then(|id| pictures.get(&id).cloned()),
            has_password: item.get("wp:post_password").is_some(),
        };
        content.pages.push(article.record(&home, &[], locale));
    }
    content.menus = placed(&menus)
        .into_iter()
        .filter_map(|(place, slug, id, guessed)| {
            let of_menu = entries.iter().filter(|e| e.menu.as_deref() == Some(slug));
            let entry = |item: &Item| {
                let object_id = item.meta("_menu_item_object_id");
                let own = item.get("title");
                let of_target = || object_id.as_ref().and_then(|id| names.get(id).cloned());
                Some(Entry {
                    id: item.id()?,
                    parent: item
                        .meta("_menu_item_menu_item_parent")
                        .filter(|id| id != "0"),
                    order: item
                        .get("wp:menu_order")
                        .and_then(|n| n.parse().ok())
                        .unwrap_or(0),
                    label: own.or_else(of_target)?,
                    kind: item.meta("_menu_item_type").unwrap_or_default(),
                    object: item.meta("_menu_item_object").unwrap_or_default(),
                    url: item.meta("_menu_item_url").unwrap_or_default(),
                    object_id,
                })
            };
            let entries: Vec<Entry> = of_menu.filter_map(entry).collect();
            if entries.is_empty() {
                return None;
            }
            let mut menu = content::menu(id.to_owned(), place, entries, (&home, locale));
            menu.notes
                .extend(guessed.then(|| note("menu_place_guessed", slug)));
            Some(Ok(menu))
        })
        .collect();
    Ok(content)
}

/// The file names the parent by its slug.
fn categories(terms: &[Item], locale: &str) -> Vec<Result<Record, Note>> {
    let ids: HashMap<String, String> = terms
        .iter()
        .filter_map(|t| Some((t.get("wp:term_slug")?, t.get("wp:term_id")?)))
        .collect();
    let of_api = |t: &Item| {
        json!({
            "id": t.get("wp:term_id"),
            "name": t.get("wp:term_name"),
            "slug": t.get("wp:term_slug"),
            "description": t.get("wp:term_description"),
            "parent": t.get("wp:term_parent").and_then(|slug| ids.get(&slug)),
        })
    };
    let all: Vec<Value> = terms.iter().map(of_api).collect();
    let found = shop::categories(&all, &HashMap::new(), locale);
    found.into_iter().map(Ok).collect()
}

/// The file does not say where the theme shows a menu: its name does, else the first is the main
/// one.
fn placed(menus: &[(String, SourceId, String)]) -> Vec<(Place, &str, &SourceId, bool)> {
    let named = |wanted: Place| {
        menus
            .iter()
            .find(|(slug, _, name)| content::place(name).or(content::place(slug)) == Some(wanted))
            .map(|(slug, id, _)| (wanted, slug.as_str(), id, false))
    };
    let footer = named(Place::Footer);
    let first = || {
        let unnamed =
            |slug: &str, name: &str| content::place(name).or(content::place(slug)).is_none();
        let (slug, id, _) = menus.iter().find(|(slug, _, name)| unnamed(slug, name))?;
        Some((Place::Main, slug.as_str(), id, true))
    };
    named(Place::Main)
        .or_else(first)
        .into_iter()
        .chain(footer)
        .collect()
}
