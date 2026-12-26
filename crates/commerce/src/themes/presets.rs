//! Theme presets (SHOP-260): looks and layouts of one theme that a shop can switch between. The
//! theme's source lists them (`src/theme/presets.json`) and holds the chosen one
//! (`src/theme/active.json` and `theme.tokens.json`), so a switch is a change of the shop's own
//! source that goes through the usual build, checks, preview and publish. See
//! `docs/decisions/theme-presets.md`.

use std::collections::{BTreeMap, BTreeSet};

use object_store::signer::Method;
use platform::Error;
use platform::db::TenantTx;
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use utoipa::ToSchema;

use super::archive::{self, Source, TOKENS_FILE};
use super::revisions::{Change, PRESIGN_TTL, RevisionSummary, active_id, create, revision_source};
use super::{look, object_key};

pub(super) const PLATFORM_DIR: &str = "src/theme/";
const REGISTRY: &str = "src/theme/presets.json";
const ACTIVE: &str = "src/theme/active.json";
const VARIANTS_DIR: &str = "src/variants/";
const PICTURES: &str = "public/presets/";
const PARKED_CHECK: &str = ".off";

type Texts = BTreeMap<String, String>;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Preset {
    key: String,
    name: Texts,
    audience: Texts,
    variants: BTreeMap<String, String>,
    style: BTreeMap<String, String>,
    tokens: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Active {
    preset: String,
    variants: BTreeMap<String, String>,
    style: BTreeMap<String, String>,
    overrides: Value,
}

/// A preset the shop can try.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct PresetCard {
    pub key: String,
    /// By language of the admin (`cs`, `sk`, `en`).
    pub name: Texts,
    /// Which shops it is for, in one sentence.
    pub audience: Texts,
    /// Presigned URL, valid for 5 minutes (A21).
    pub picture: String,
}

/// The presets of the live theme. Empty for a theme from before the presets.
#[derive(Debug, Clone, Default, Serialize, ToSchema)]
pub struct PresetGallery {
    pub current: Option<String>,
    pub items: Vec<PresetCard>,
}

/// What of the shop's own changes a version does not show. Both come back with the preset they
/// were made in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LeftOut {
    /// Requests of AI edits to a part that this preset lays out differently.
    pub edits: Vec<String>,
    /// Own colours that would be hard to read here, for example `colors.muted`.
    pub look: Vec<String>,
}

struct Presets {
    all: Vec<Preset>,
    active: Active,
}

impl Presets {
    fn of(source: &Source) -> Option<Self> {
        let all: Vec<Preset> = serde_json::from_slice(source.files.get(REGISTRY)?).ok()?;
        let active = serde_json::from_slice(source.files.get(ACTIVE)?).ok()?;
        let plain = |key: &str| {
            key.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        };
        all.iter()
            .all(|p| plain(&p.key) && archive::validate_tokens(&p.tokens).is_ok())
            .then_some(Self { all, active })
    }

    fn get(&self, key: &str) -> Option<&Preset> {
        self.all.iter().find(|p| p.key == key)
    }
}

pub async fn preset_gallery(tx: &mut TenantTx, storage: &Storage) -> Result<PresetGallery, Error> {
    let Some(live) = active_id(tx).await? else {
        return Ok(PresetGallery::default());
    };
    let Some(presets) = Presets::of(&revision_source(tx, storage, live).await?) else {
        return Ok(PresetGallery::default());
    };
    let Some(artifact) = sqlx::query_scalar!(
        "SELECT artifact_id FROM theme_revisions WHERE id = $1",
        live
    )
    .fetch_one(&mut **tx)
    .await?
    else {
        return Ok(PresetGallery::default());
    };
    let mut items = Vec::new();
    for p in presets.all {
        let picture = object_key(&artifact, &format!("client/presets/{}.webp", p.key));
        let picture = storage
            .private_signer
            .signed_url(Method::GET, &picture, PRESIGN_TTL)
            .await?;
        items.push(PresetCard {
            key: p.key,
            name: p.name,
            audience: p.audience,
            picture: picture.to_string(),
        });
    }
    Ok(PresetGallery {
        current: Some(presets.active.preset),
        items,
    })
}

/// A new version of the live theme with preset `key`: the shop's source with everything it
/// changed in it, the layout of the preset, and its colours, fonts and corners under the shop's
/// own ones.
pub async fn switch_preset(
    tx: &mut TenantTx,
    storage: &Storage,
    actor: &str,
    key: &str,
) -> Result<RevisionSummary, Error> {
    let no_presets = || Error::Conflict {
        code: "no_presets",
        detail: "the live theme is older than the presets; start from the latest default theme"
            .into(),
    };
    let live = active_id(tx).await?.ok_or_else(no_presets)?;
    let mut source = revision_source(tx, storage, live).await?;
    let presets = Presets::of(&source).ok_or_else(no_presets)?;
    let target = presets.get(key).ok_or(Error::NotFound)?;
    if presets.active.preset == key {
        return Err(Error::Conflict {
            code: "preset_in_use",
            detail: format!("the shop already uses {key}"),
        });
    }
    let look = apply(&mut source, &presets, target)?;
    let edits = park_checks_of_hidden_edits(tx, live, &mut source, &presets.active, target).await?;
    let left_out = LeftOut { edits, look };
    let revision = create(
        tx,
        storage,
        actor,
        Change::Preset,
        Some(live),
        &source,
        None,
    )
    .await?;
    sqlx::query!(
        "UPDATE theme_revisions SET left_out = $2 WHERE id = $1",
        revision.id,
        json!(left_out)
    )
    .execute(&mut **tx)
    .await?;
    Ok(revision)
}

/// Gives `fresh`, the latest default source with its own preset, the values of the look that the
/// shop chose itself, without those of the preset that `live` has.
pub(super) fn keep_own_look(fresh: &mut Source, live: &Source) -> Result<(), Error> {
    let (Some(new), Some(old)) = (Presets::of(fresh), Presets::of(live)) else {
        return Ok(());
    };
    let Some(target) = new.get(&new.active.preset) else {
        return Ok(());
    };
    if let Some(tokens) = live.files.get(TOKENS_FILE) {
        fresh.files.insert(TOKENS_FILE.to_owned(), tokens.clone());
    }
    apply(fresh, &old, target)?;
    Ok(())
}

fn apply(source: &mut Source, from: &Presets, target: &Preset) -> Result<Vec<String>, Error> {
    let look = source
        .files
        .get(TOKENS_FILE)
        .and_then(|b| archive::parse_tokens(b).ok())
        .ok_or_else(|| Error::Internal("the live theme has no valid tokens".into()))?;
    let defaults = from.get(&from.active.preset).map(|p| &p.tokens);
    let overrides = own_values(&look, defaults, &from.active.overrides);
    let (tokens, left_out) = look::readable_with(&target.tokens, &overrides);
    let active = Active {
        preset: target.key.clone(),
        variants: target.variants.clone(),
        style: target.style.clone(),
        overrides,
    };
    source.files.insert(
        ACTIVE.to_owned(),
        archive::tokens_file(&serde_json::to_value(active).unwrap_or_default()),
    );
    source
        .files
        .insert(TOKENS_FILE.to_owned(), archive::tokens_file(&tokens));
    Ok(left_out)
}

fn own_values(look: &Value, defaults: Option<&Value>, before: &Value) -> Value {
    let mut own = Map::new();
    for group in look::GROUPS {
        let mut values = Map::new();
        for (key, value) in look[group].as_object().into_iter().flatten() {
            let default = defaults.map(|d| &d[group][key]);
            let earlier = before[group].get(key);
            if default != Some(value) {
                values.insert(key.clone(), value.clone());
            } else if let Some(earlier) = earlier {
                values.insert(key.clone(), earlier.clone());
            }
        }
        if !values.is_empty() {
            own.insert(group.to_owned(), Value::Object(values));
        }
    }
    Value::Object(own)
}

async fn park_checks_of_hidden_edits(
    tx: &mut TenantTx,
    live: uuid::Uuid,
    source: &mut Source,
    current: &Active,
    target: &Preset,
) -> Result<Vec<String>, Error> {
    let edits = sqlx::query!(
        r#"WITH RECURSIVE line AS (
               SELECT id, parent_id, change, ai_run_id, number FROM theme_revisions WHERE id = $1
               UNION ALL
               SELECT r.id, r.parent_id, r.change, r.ai_run_id, r.number
               FROM line JOIN theme_revisions r ON r.id = line.parent_id
               WHERE line.change NOT IN ('default', 'fork', 'reset')
           )
           SELECT a.prompt, a.diff AS "diff!" FROM line JOIN ai_theme_runs a ON a.id = line.ai_run_id
           WHERE a.diff IS NOT NULL ORDER BY line.number"#,
        live
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut lost = Vec::new();
    for edit in edits {
        let files = changed_files(&edit.diff);
        let hidden = files.iter().any(|f| is_hidden(f, &target.variants));
        let seen = !files.iter().any(|f| is_hidden(f, &current.variants));
        for check in files.iter().filter(|f| f.starts_with("checks/")) {
            let parked = format!("{check}{PARKED_CHECK}");
            let (from, to) = if hidden {
                ((*check).to_owned(), parked)
            } else {
                (parked, (*check).to_owned())
            };
            if let Some(bytes) = source.files.remove(&from) {
                source.files.insert(to, bytes);
            }
        }
        if hidden && seen {
            lost.push(edit.prompt);
        }
    }
    Ok(lost)
}

fn changed_files(diff: &str) -> BTreeSet<&str> {
    diff.lines()
        .filter_map(|l| l.strip_prefix("+++ b/").or(l.strip_prefix("--- a/")))
        .collect()
}

fn is_hidden(path: &str, variants: &BTreeMap<String, String>) -> bool {
    let Some((part, rest)) = path
        .strip_prefix(VARIANTS_DIR)
        .and_then(|p| p.split_once('/'))
    else {
        return false;
    };
    let name = rest.split(['/', '.']).next().unwrap_or(rest);
    variants.get(part).is_some_and(|shown| shown != name)
}

pub(super) fn hidden_files(files: &BTreeMap<String, Vec<u8>>) -> impl Fn(&str) -> bool + use<> {
    let variants = files
        .get(ACTIVE)
        .and_then(|b| serde_json::from_slice::<Active>(b).ok())
        .map(|a| a.variants)
        .unwrap_or_default();
    move |path| path.starts_with(PICTURES) || is_hidden(path, &variants)
}
