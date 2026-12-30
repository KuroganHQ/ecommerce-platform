use std::collections::BTreeSet;

use platform::Error;
use platform::db::TenantTx;
use platform::storage::Storage;
use serde::Serialize;
use utoipa::ToSchema;

use super::revisions::{
    Change, RevisionSummary, Version, active_id, create, default_source, newest_unpublished_from,
    revision_source, shows, still_usable,
};
use super::{DEFAULT_THEME, active_origin, look};
use crate::components::Component;

const FOLDER: &str = "src/sections/custom/";
const HOLDER: &str = "src/sections/component.astro";
const MODULE_ENDINGS: [&str; 6] = ["", ".ts", ".tsx", ".astro", ".js", "/index.ts"];

#[derive(Debug, Serialize, ToSchema)]
pub struct ComponentLibrary {
    /// The components of the live theme that every shop gets. The others are the shop's own.
    pub ready_made: Vec<String>,
    /// Ready-made components that the shop's own theme does not have.
    pub missing: Vec<Component>,
    /// The version with the missing ones, when it was already made from what is live.
    pub version: Option<RevisionSummary>,
}

pub async fn component_library(tx: &mut TenantTx) -> Result<ComponentLibrary, Error> {
    let live = shows(tx, Version::Live).await?.components;
    let current = sqlx::query_scalar!(
        "SELECT artifact_id FROM platform.artifact_channels WHERE name = $1",
        DEFAULT_THEME
    )
    .fetch_optional(&mut **tx)
    .await?;
    let mut library = match &current {
        Some(id) => shows(tx, Version::Artifact(id)).await?.components,
        None => Vec::new(),
    };
    let ready_made = live
        .iter()
        .filter(|c| library.iter().any(|l| l.key == c.key && l.name == c.name));
    let ready_made = ready_made.map(|c| c.key.clone()).collect();
    if active_origin(tx).await?.as_deref() == Some("custom") {
        library.retain(|l| live.iter().all(|c| c.key != l.key));
    } else {
        library.clear();
    }
    Ok(ComponentLibrary {
        ready_made,
        version: match active_id(tx).await? {
            Some(live) if !library.is_empty() => {
                match newest_unpublished_from(tx, live, Change::Components).await? {
                    Some(made) if still_usable(tx, made.id).await? => Some(made),
                    _ => None,
                }
            }
            _ => None,
        },
        missing: library,
    })
}

pub async fn add_components(
    tx: &mut TenantTx,
    storage: &Storage,
    actor: &str,
) -> Result<RevisionSummary, Error> {
    let nothing_new = || Error::Conflict {
        code: "no_new_components",
        detail: "the live theme already has every ready-made component".into(),
    };
    if active_origin(tx).await?.as_deref() != Some("custom") {
        return Err(nothing_new());
    }
    let live = active_id(tx).await?.ok_or_else(nothing_new)?;
    let made_from_look = look::newest_number(tx, live).await?;
    let mut source = revision_source(tx, storage, live).await?;
    let own: BTreeSet<String> = source.files.keys().filter_map(|p| key_of(p)).collect();
    let library = default_source(tx, storage).await?.files;
    let mut wanted: Vec<String> = library
        .keys()
        .filter(|path| key_of(path).is_some_and(|key| !own.contains(&key)))
        .cloned()
        .collect();
    if wanted.is_empty() {
        return Err(nothing_new());
    }
    wanted.push(HOLDER.to_owned());
    while let Some(path) = wanted.pop() {
        let Some(bytes) = library.get(&path) else {
            continue;
        };
        if source.files.contains_key(&path) {
            continue;
        }
        for module in imports(&path, &String::from_utf8_lossy(bytes)) {
            let files = MODULE_ENDINGS.map(|ending| format!("{module}{ending}"));
            if !files.iter().any(|file| source.files.contains_key(file)) {
                wanted.extend(files.into_iter().find(|file| library.contains_key(file)));
            }
        }
        source.files.insert(path, bytes.clone());
    }
    let revision = create(
        tx,
        storage,
        actor,
        Change::Components,
        Some(live),
        &source,
        None,
    )
    .await?;
    sqlx::query!(
        "UPDATE theme_revisions SET made_from_look = $2 WHERE id = $1",
        revision.id,
        made_from_look
    )
    .execute(&mut **tx)
    .await?;
    Ok(revision)
}

/// The files next to `file` that its text names, without the ending that an import may leave out.
fn imports(file: &str, text: &str) -> Vec<String> {
    text.split(['"', '\''])
        .filter(|name| name.starts_with("./") || name.starts_with("../"))
        .filter_map(|name| {
            let mut path: Vec<&str> = file.split('/').collect();
            path.pop();
            for part in name.split('/') {
                match part {
                    "." => {}
                    ".." => {
                        path.pop()?;
                    }
                    part => path.push(part),
                }
            }
            Some(path.join("/"))
        })
        .collect()
}

fn key_of(path: &str) -> Option<String> {
    let (key, _) = path.strip_prefix(FOLDER)?.rsplit_once('.')?;
    Some(key.to_owned())
}
