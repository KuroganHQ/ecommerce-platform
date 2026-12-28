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
use uuid::Uuid;

use super::archive::{self, Source, TOKENS_FILE};
use super::revisions::{Change, PRESIGN_TTL, RevisionSummary, active_id, create, revision_source};
use super::{look, object_key};

const REGISTRY: &str = "src/theme/presets.json";
const ACTIVE: &str = "src/theme/active.json";
const VARIANTS_DIR: &str = "src/variants/";
const PICTURES: &str = "public/presets/";
const FONT_LICENCES: &str = "src/fonts/OFL-";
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    left_out: Vec<String>,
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

pub(crate) struct Choices {
    pub current: String,
    /// The shop chose colours or fonts itself, in the live theme or in one before it.
    pub own_look: bool,
    all: Vec<Preset>,
}

pub(crate) async fn choices(
    tx: &mut TenantTx,
    storage: &Storage,
) -> Result<Option<Choices>, Error> {
    let Some(live) = active_id(tx).await? else {
        return Ok(None);
    };
    let source = revision_source(tx, storage, live).await?;
    let Some(presets) = Presets::of(&source) else {
        return Ok(None);
    };
    let looks = looks_since_the_switch(tx, live).await?;
    let own = own_look(&source, &presets, &looks, |tokens| tokens)?;
    Ok(Some(Choices {
        own_look: own["colors"].is_object() || own["fonts"].is_object(),
        current: presets.active.preset,
        all: presets.all,
    }))
}

impl Choices {
    pub fn list(&self) -> impl Iterator<Item = (&str, Option<&String>, &Value)> {
        let all = self.all.iter();
        all.map(|p| (p.key.as_str(), p.audience.get("en"), &p.tokens))
    }

    pub fn fitting(&self, key: &str, wanted: &Value) -> Option<Value> {
        let preset = self.all.iter().find(|p| p.key == key)?;
        Some(look::fitting(&preset.key, &preset.tokens, wanted))
    }
}

/// A new version of the live theme with preset `key`: the shop's source with everything it
/// changed in it, the layout of the preset, and its colours, fonts and corners under the shop's
/// own ones. `own` are values of the look the shop chose together with the preset.
pub async fn switch_preset(
    tx: &mut TenantTx,
    storage: &Storage,
    actor: &str,
    key: &str,
    own: &Value,
) -> Result<RevisionSummary, Error> {
    let no_presets = || Error::Conflict {
        code: "no_presets",
        detail: "the live theme is older than the presets; start from the latest default theme"
            .into(),
    };
    let live = active_id(tx).await?.ok_or_else(no_presets)?;
    let made_from_look = sqlx::query_scalar!(
        "SELECT max(number) FROM theme_looks WHERE revision_id = $1",
        live
    )
    .fetch_one(&mut **tx)
    .await?;
    let mut source = revision_source(tx, storage, live).await?;
    let presets = Presets::of(&source).ok_or_else(no_presets)?;
    let target = presets.get(key).ok_or(Error::NotFound)?;
    if presets.active.preset == key {
        return Err(Error::Conflict {
            code: "preset_in_use",
            detail: format!("the shop already uses {key}"),
        });
    }
    let looks = looks_since_the_switch(tx, live).await?;
    let look = apply(&mut source, &presets, target, &looks, own)?;
    let requests = requests_behind(tx, storage, live).await?;
    let edits = park_checks_of_hidden_edits(&mut source, requests, &presets.active, target);
    let left_out = LeftOut { edits, look };
    let mut revision = create(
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
        "UPDATE theme_revisions SET left_out = $2, preset = $3, made_from_look = $4 WHERE id = $1",
        revision.id,
        json!(left_out),
        key,
        made_from_look
    )
    .execute(&mut **tx)
    .await?;
    revision.preset = Some(key.to_owned());
    Ok(revision)
}

/// Gives `fresh`, the latest default source with its own preset, the values of the look that the
/// shop chose itself, without those of the preset that `live` has.
pub(super) async fn keep_own_look(
    tx: &mut TenantTx,
    storage: &Storage,
    fresh: &mut Source,
    live: Uuid,
) -> Result<(), Error> {
    let shown = revision_source(tx, storage, live).await?;
    let (Some(new), Some(old)) = (Presets::of(fresh), Presets::of(&shown)) else {
        return Ok(());
    };
    let Some(target) = new.get(&new.active.preset) else {
        return Ok(());
    };
    if let Some(tokens) = shown.files.get(TOKENS_FILE) {
        fresh.files.insert(TOKENS_FILE.to_owned(), tokens.clone());
    }
    let looks = looks_since_the_switch(tx, live).await?;
    apply(fresh, &old, target, &looks, &json!({}))?;
    Ok(())
}

async fn looks_since_the_switch(tx: &mut TenantTx, live: Uuid) -> Result<Vec<Value>, Error> {
    Ok(sqlx::query_scalar!(
        "WITH RECURSIVE line AS (
             SELECT id, parent_id, change FROM theme_revisions WHERE id = $1
             UNION ALL
             SELECT r.id, r.parent_id, r.change
             FROM line JOIN theme_revisions r ON r.id = line.parent_id
             WHERE line.change NOT IN ('default', 'fork', 'reset', 'preset')
         )
         SELECT l.tokens FROM line JOIN theme_looks l ON l.revision_id = line.id",
        live
    )
    .fetch_all(&mut **tx)
    .await?)
}

fn own_look(
    source: &Source,
    shown: &Presets,
    looks: &[Value],
    dress: impl Fn(Value) -> Value,
) -> Result<Value, Error> {
    let look = source
        .files
        .get(TOKENS_FILE)
        .and_then(|b| archive::parse_tokens(b).ok())
        .ok_or_else(|| Error::Internal("the live theme has no valid tokens".into()))?;
    let defaults = shown.get(&shown.active.preset);
    let defaults = defaults.map(|p| dress(p.tokens.clone()));
    Ok(own_values(
        &dress(look),
        defaults.as_ref(),
        &shown.active,
        looks,
    ))
}

fn apply(
    source: &mut Source,
    from: &Presets,
    target: &Preset,
    looks: &[Value],
    chosen: &Value,
) -> Result<Vec<String>, Error> {
    let has_ink = target.tokens["colors"]["panel-ink"].is_string();
    let inked = |tokens: Value| {
        if has_ink {
            look::with_panel_ink(tokens)
        } else {
            tokens
        }
    };
    let mut overrides = own_look(source, from, looks, inked)?;
    for group in look::GROUPS {
        for (key, value) in chosen[group].as_object().into_iter().flatten() {
            overrides[group][key] = value.clone();
        }
    }
    let (tokens, left_out) = look::readable_with(&target.key, &target.tokens, &overrides);
    let active = Active {
        preset: target.key.clone(),
        variants: target.variants.clone(),
        style: target.style.clone(),
        overrides,
        left_out: left_out.clone(),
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

fn own_values(look: &Value, defaults: Option<&Value>, before: &Active, looks: &[Value]) -> Value {
    let mut own = Map::new();
    for group in look::GROUPS {
        let mut values = Map::new();
        for (key, value) in look[group].as_object().into_iter().flatten() {
            let earlier = before.overrides[group].get(key);
            let gave_way = before.left_out.contains(&format!("{group}.{key}"))
                && looks
                    .iter()
                    .all(|saved| saved[group].get(key).is_none_or(|v| v == value));
            let chosen = if defaults.map(|d| &d[group][key]) != Some(value) {
                Some(value)
            } else {
                earlier.filter(|earlier| gave_way || *earlier == value)
            };
            if let Some(chosen) = chosen {
                values.insert(key.clone(), chosen.clone());
            }
        }
        if !values.is_empty() {
            own.insert(group.to_owned(), Value::Object(values));
        }
    }
    Value::Object(own)
}

struct Request {
    prompts: Vec<String>,
    files: BTreeSet<String>,
}

async fn requests_behind(
    tx: &mut TenantTx,
    storage: &Storage,
    live: Uuid,
) -> Result<Vec<Request>, Error> {
    let edits = sqlx::query!(
        r#"WITH RECURSIVE line AS (
               SELECT id, parent_id, change, ai_run_id, number FROM theme_revisions WHERE id = $1
               UNION ALL
               SELECT r.id, r.parent_id, r.change, r.ai_run_id, r.number
               FROM line JOIN theme_revisions r ON r.id = line.parent_id
               WHERE line.change NOT IN ('default', 'fork', 'reset')
           )
           SELECT line.id AS "revision!", a.id AS run, a.base_revision_id, a.diff AS "diff!"
           FROM line JOIN ai_theme_runs a ON a.id = line.ai_run_id
           WHERE a.diff IS NOT NULL ORDER BY line.number"#,
        live
    )
    .fetch_all(&mut **tx)
    .await?;
    let mut all = Vec::new();
    for edit in edits {
        let steps = sqlx::query!(
            r#"WITH RECURSIVE way AS (
                   SELECT id, continues_run_id, 1 AS back FROM ai_theme_runs WHERE id = $1
                   UNION ALL
                   SELECT r.id, r.continues_run_id, way.back + 1
                   FROM way JOIN ai_theme_runs r ON r.id = way.continues_run_id
               )
               SELECT r.prompt, r.start_revision_id FROM way JOIN ai_theme_runs r ON r.id = way.id
               ORDER BY way.back DESC"#,
            edit.run
        )
        .fetch_all(&mut **tx)
        .await?;
        let prompts: Vec<String> = steps.iter().map(|s| s.prompt.clone()).collect();
        let versions: Vec<Uuid> = std::iter::once(edit.base_revision_id)
            .chain(steps.iter().filter_map(|s| s.start_revision_id))
            .chain([edit.revision])
            .collect();
        match files_changed_by_each_and_kept(tx, storage, &versions).await {
            Ok(files) if files.len() == prompts.len() => {
                all.extend(
                    prompts
                        .into_iter()
                        .zip(files)
                        .map(|(prompt, files)| Request {
                            prompts: vec![prompt],
                            files,
                        }),
                );
            }
            _ => all.push(Request {
                prompts,
                files: changed_files(&edit.diff),
            }),
        }
    }
    Ok(all)
}

async fn files_changed_by_each_and_kept(
    tx: &mut TenantTx,
    storage: &Storage,
    versions: &[Uuid],
) -> Result<Vec<BTreeSet<String>>, Error> {
    let mut sources = Vec::new();
    for version in versions {
        sources.push(revision_source(tx, storage, *version).await?.files);
    }
    let differ =
        |a: &BTreeMap<String, Vec<u8>>, b: &BTreeMap<String, Vec<u8>>| -> BTreeSet<String> {
            let paths = a.keys().chain(b.keys());
            paths.filter(|p| a.get(*p) != b.get(*p)).cloned().collect()
        };
    let left = match (sources.first(), sources.last()) {
        (Some(first), Some(last)) => differ(first, last),
        _ => BTreeSet::new(),
    };
    Ok(sources
        .windows(2)
        .map(|pair| &differ(&pair[0], &pair[1]) & &left)
        .collect())
}

fn park_checks_of_hidden_edits(
    source: &mut Source,
    requests: Vec<Request>,
    current: &Active,
    target: &Preset,
) -> Vec<String> {
    let mut lost = Vec::new();
    let mut checks: BTreeMap<String, bool> = BTreeMap::new();
    for request in requests {
        let mut hidden = request
            .files
            .iter()
            .filter(|f| is_hidden(f, &target.variants))
            .peekable();
        let parks = hidden.peek().is_some();
        if hidden.any(|f| !is_hidden(f, &current.variants)) {
            for prompt in request.prompts {
                if !lost.contains(&prompt) {
                    lost.push(prompt);
                }
            }
        }
        for check in request.files.iter().filter(|f| f.starts_with("checks/")) {
            *checks.entry(check.clone()).or_default() |= parks;
        }
    }
    for (check, parks) in checks {
        let parked = format!("{check}{PARKED_CHECK}");
        let (from, to) = if parks {
            (check, parked)
        } else {
            (parked, check)
        };
        if let Some(bytes) = source.files.remove(&from) {
            source.files.insert(to, bytes);
        }
    }
    lost
}

fn changed_files(diff: &str) -> BTreeSet<String> {
    diff.lines()
        .filter_map(|l| l.strip_prefix("+++ b/").or(l.strip_prefix("--- a/")))
        .map(str::to_owned)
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

pub(super) fn is_platform_file(path: &str) -> bool {
    matches!(path, REGISTRY | ACTIVE)
}

pub(super) fn hidden_files(files: &BTreeMap<String, Vec<u8>>) -> impl Fn(&str) -> bool + use<> {
    let has_presets = files.contains_key(REGISTRY);
    let variants = files
        .get(ACTIVE)
        .filter(|_| has_presets)
        .and_then(|b| serde_json::from_slice::<Active>(b).ok())
        .map(|a| a.variants)
        .unwrap_or_default();
    move |path| {
        let kept_apart = path.starts_with(PICTURES) || path.starts_with(FONT_LICENCES);
        (has_presets && kept_apart) || is_hidden(path, &variants)
    }
}
