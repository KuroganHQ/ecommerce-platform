//! Menus by handle (spec §7.5): `main` (header) and `footer` are what the default theme shows.
//! Entries link to a category, product, page or URL, at most two levels deep. Targets are
//! resolved when the storefront renders (a deleted or unpublished target drops the entry).

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use platform::Error;
use platform::db::TenantTx;
use serde::{Deserialize, Serialize};
use serde_json::json;
use utoipa::ToSchema;
use uuid::Uuid;

use super::blocks::href_ok;
use crate::audit;
use crate::catalog::{I18n, check_i18n, code_valid};
use crate::markets::invalid;

pub const MAX_ENTRIES: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MenuLink {
    Category {
        id: Uuid,
    },
    Product {
        id: Uuid,
    },
    /// A CMS page, legal page or blog post.
    Page {
        id: Uuid,
    },
    /// A shop path (`/search?q=x`) or an `https:`/`mailto:`/`tel:` URL.
    Url {
        url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MenuEntry {
    /// Label per locale; empty = the target's own name (required for URLs).
    #[serde(default)]
    pub label_i18n: I18n,
    pub link: MenuLink,
    /// Second level (entries here cannot have children).
    #[serde(default)]
    #[schema(no_recursion)]
    pub children: Vec<MenuEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct MenuInput {
    pub items: Vec<MenuEntry>,
}

/// A category, product or page an entry links to, by the names the shop gave it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct MenuTarget {
    pub id: Uuid,
    pub name: I18n,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Menu {
    pub id: Uuid,
    #[schema(example = "main")]
    pub handle: String,
    pub items: Vec<MenuEntry>,
    /// What the entries link to; a target that no longer exists is missing here.
    pub targets: Vec<MenuTarget>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct MenuList {
    pub items: Vec<Menu>,
}

fn check_entries(entries: &[MenuEntry], depth: usize) -> Result<(), Error> {
    if entries.len() > MAX_ENTRIES {
        return Err(invalid(
            "invalid_menu",
            format!("a menu level has at most {MAX_ENTRIES} entries"),
        ));
    }
    for e in entries {
        check_i18n("label", "invalid_menu", &e.label_i18n, 100, false)?;
        if let MenuLink::Url { url } = &e.link {
            if !href_ok(url) {
                return Err(invalid(
                    "invalid_href",
                    "menu URLs must be a shop path (/...) or an https:, mailto: or tel: URL",
                ));
            }
            if e.label_i18n.is_empty() {
                return Err(invalid("invalid_menu", "URL entries need a label"));
            }
        }
        if depth > 0 && !e.children.is_empty() {
            return Err(invalid("invalid_menu", "menus have at most two levels"));
        }
        check_entries(&e.children, depth + 1)?;
    }
    Ok(())
}

impl MenuInput {
    pub fn validate(&self) -> Result<(), Error> {
        check_entries(&self.items, 0)
    }
}

#[derive(Default)]
struct Linked {
    categories: BTreeSet<Uuid>,
    products: BTreeSet<Uuid>,
    pages: BTreeSet<Uuid>,
}

impl Linked {
    fn of(entries: &[MenuEntry]) -> Self {
        let mut linked = Self::default();
        for e in entries
            .iter()
            .flat_map(|e| std::iter::once(e).chain(&e.children))
        {
            match &e.link {
                MenuLink::Category { id } => linked.categories.insert(*id),
                MenuLink::Product { id } => linked.products.insert(*id),
                MenuLink::Page { id } => linked.pages.insert(*id),
                MenuLink::Url { .. } => false,
            };
        }
        linked
    }

    fn extend(&mut self, other: Self) {
        self.categories.extend(other.categories);
        self.products.extend(other.products);
        self.pages.extend(other.pages);
    }

    fn len(&self) -> usize {
        self.categories.len() + self.products.len() + self.pages.len()
    }

    fn named(&self, names: &BTreeMap<Uuid, I18n>) -> Vec<MenuTarget> {
        [&self.categories, &self.products, &self.pages]
            .into_iter()
            .flatten()
            .filter_map(|id| {
                let name = names.get(id)?.clone();
                Some(MenuTarget { id: *id, name })
            })
            .collect()
    }

    async fn names(&self, tx: &mut TenantTx) -> Result<BTreeMap<Uuid, I18n>, Error> {
        let ids = |set: &BTreeSet<Uuid>| set.iter().copied().collect::<Vec<_>>();
        sqlx::query!(
            r#"SELECT c.id AS "id!",
                      coalesce((SELECT jsonb_object_agg(t.locale, t.name)
                                FROM category_translations t WHERE t.category_id = c.id), '{}')
                          AS "name!"
               FROM categories c WHERE c.id = ANY($1)
               UNION ALL
               SELECT p.id, coalesce((SELECT jsonb_object_agg(t.locale, t.name)
                                      FROM product_translations t WHERE t.product_id = p.id), '{}')
               FROM products p WHERE p.id = ANY($2)
               UNION ALL
               SELECT g.id, coalesce((SELECT jsonb_object_agg(t.locale, t.title)
                                      FROM page_translations t WHERE t.page_id = g.id), '{}')
               FROM pages g WHERE g.id = ANY($3)"#,
            &ids(&self.categories),
            &ids(&self.products),
            &ids(&self.pages)
        )
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|r| Ok((r.id, serde_json::from_value(r.name).map_err(internal)?)))
        .collect()
    }
}

fn check_handle(handle: &str) -> Result<(), Error> {
    if code_valid(handle) {
        Ok(())
    } else {
        Err(invalid(
            "invalid_handle",
            "handle: [a-z0-9][a-z0-9_-]{0,63} (main, footer, ...)",
        ))
    }
}

fn internal(e: serde_json::Error) -> Error {
    Error::Internal(e.to_string())
}

pub async fn list(tx: &mut TenantTx) -> Result<MenuList, Error> {
    let mut items = sqlx::query!("SELECT id, handle, items, updated_at FROM menus ORDER BY handle")
        .fetch_all(&mut **tx)
        .await?
        .into_iter()
        .map(|r| {
            Ok(Menu {
                id: r.id,
                handle: r.handle,
                items: serde_json::from_value(r.items).map_err(internal)?,
                targets: Vec::new(),
                updated_at: r.updated_at,
            })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut linked = Linked::default();
    for menu in &items {
        linked.extend(Linked::of(&menu.items));
    }
    let names = linked.names(tx).await?;
    for menu in &mut items {
        menu.targets = Linked::of(&menu.items).named(&names);
    }
    Ok(MenuList { items })
}

/// The stored entries of a menu (storefront rendering), if it exists.
pub async fn entries(tx: &mut TenantTx, handle: &str) -> Result<Option<Vec<MenuEntry>>, Error> {
    sqlx::query_scalar!("SELECT items FROM menus WHERE handle = $1", handle)
        .fetch_optional(&mut **tx)
        .await?
        .map(|v| serde_json::from_value(v).map_err(internal))
        .transpose()
}

/// Creates or replaces the menu `handle`.
pub async fn put(
    tx: &mut TenantTx,
    actor: &str,
    handle: &str,
    input: &MenuInput,
) -> Result<Menu, Error> {
    check_handle(handle)?;
    input.validate()?;
    let linked = Linked::of(&input.items);
    let names = linked.names(tx).await?;
    if names.len() != linked.len() {
        return Err(invalid(
            "unknown_reference",
            "a menu entry links to a category, product or page that does not exist",
        ));
    }
    let items = serde_json::to_value(&input.items).map_err(internal)?;
    let row = sqlx::query!(
        "INSERT INTO menus (tenant_id, handle, items) VALUES ($1, $2, $3)
         ON CONFLICT (tenant_id, handle) DO UPDATE SET items = $3, updated_at = now()
         RETURNING id, updated_at",
        tx.tenant_id(),
        handle,
        items
    )
    .fetch_one(&mut **tx)
    .await?;
    let menu = Menu {
        id: row.id,
        handle: handle.to_owned(),
        items: input.items.clone(),
        targets: linked.named(&names),
        updated_at: row.updated_at,
    };
    audit::record(
        tx,
        actor,
        "menu.saved",
        "menu",
        Some(&row.id.to_string()),
        &json!({ "after": {
            "id": menu.id,
            "handle": menu.handle,
            "items": menu.items,
            "updated_at": menu.updated_at,
        } }),
    )
    .await?;
    platform::queue::publish(
        &mut **tx,
        super::MENU_CHANGED_EVENT,
        &json!({ "handle": handle }),
    )
    .await?;
    Ok(menu)
}

pub async fn delete(tx: &mut TenantTx, actor: &str, handle: &str) -> Result<(), Error> {
    let id = sqlx::query_scalar!("DELETE FROM menus WHERE handle = $1 RETURNING id", handle)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)?;
    audit::record(
        tx,
        actor,
        "menu.deleted",
        "menu",
        Some(&id.to_string()),
        &json!({ "handle": handle }),
    )
    .await?;
    platform::queue::publish(
        &mut **tx,
        super::MENU_CHANGED_EVENT,
        &json!({ "handle": handle }),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use serde_json::json;

    #[test]
    fn menu_rules() {
        let ok: MenuInput = serde_json::from_value(json!({ "items": [
            { "link": { "type": "category", "id": Uuid::now_v7() }, "children": [
                { "label_i18n": { "cs": "Akce" }, "link": { "type": "url", "url": "/search?q=akce" } }
            ]},
            { "label_i18n": { "cs": "Blog" }, "link": { "type": "url", "url": "https://blog.example" } }
        ]}))
        .unwrap();
        assert!(ok.validate().is_ok());
        assert_eq!(Linked::of(&ok.items).categories.len(), 1);

        let deep: MenuInput = serde_json::from_value(json!({ "items": [
            { "label_i18n": { "cs": "a" }, "link": { "type": "url", "url": "/a" }, "children": [
                { "label_i18n": { "cs": "b" }, "link": { "type": "url", "url": "/b" }, "children": [
                    { "label_i18n": { "cs": "c" }, "link": { "type": "url", "url": "/c" } }
                ]}
            ]}
        ]}))
        .unwrap();
        assert!(deep.validate().is_err(), "three levels");

        for bad in ["javascript:alert(1)", "//evil.example", "http://x.example"] {
            let m: MenuInput = serde_json::from_value(json!({ "items": [
                { "label_i18n": { "cs": "x" }, "link": { "type": "url", "url": bad } }
            ]}))
            .unwrap();
            assert!(m.validate().is_err(), "{bad}");
        }
        let unlabeled: MenuInput = serde_json::from_value(json!({ "items": [
            { "link": { "type": "url", "url": "/x" } }
        ]}))
        .unwrap();
        assert!(unlabeled.validate().is_err());
        assert!(check_handle("main").is_ok() && check_handle("Main").is_err());
    }
}
