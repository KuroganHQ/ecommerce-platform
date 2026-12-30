//! The ready-made components (SHOP-296). A shop on the default theme has them all; a theme of
//! the shop's own gets the ones it lacks as a new version of what is live.

use std::collections::BTreeSet;

use platform::Error;
use platform::db::TenantTx;
use platform::storage::Storage;
use serde::Serialize;
use utoipa::ToSchema;

use super::revisions::{
    Change, RevisionSummary, Version, active_id, create, default_source, newest_made_from,
    revision_source, shows,
};
use super::{DEFAULT_THEME, active_origin};
use crate::components::Component;

const FOLDER: &str = "src/sections/custom/";
const HOLDER: &str = "src/sections/component.astro";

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
                newest_made_from(tx, live, Change::Components).await?
            }
            _ => None,
        },
        missing: library,
    })
}

/// A new version of the live theme with the ready-made components whose files it lacks. A file
/// that the shop has is never replaced.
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
    let mut source = revision_source(tx, storage, live).await?;
    let own: BTreeSet<String> = source.files.keys().filter_map(|p| key_of(p)).collect();
    let mut ready_made = default_source(tx, storage).await?.files;
    let holder = ready_made.remove(HOLDER);
    ready_made.retain(|path, _| key_of(path).is_some_and(|key| !own.contains(&key)));
    if ready_made.is_empty() {
        return Err(nothing_new());
    }
    source.files.extend(ready_made);
    if let Some(holder) = holder {
        source.files.entry(HOLDER.to_owned()).or_insert(holder);
    }
    create(
        tx,
        storage,
        actor,
        Change::Components,
        Some(live),
        &source,
        None,
    )
    .await
}

fn key_of(path: &str) -> Option<String> {
    let (key, _) = path.strip_prefix(FOLDER)?.rsplit_once('.')?;
    Some(key.to_owned())
}
