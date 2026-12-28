use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use object_store::ObjectStoreExt;
use platform::Error;
use platform::db::TenantTx;
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use utoipa::ToSchema;
use uuid::Uuid;

use super::{archive, manifest_paths, object_key};
use crate::audit;
use crate::experiments;
use crate::markets::invalid;
use crate::notifications::brand::{in_srgb, oklch_lightness, to_hex, wcag_contrast};

pub(super) const GROUPS: [&str; 3] = ["colors", "fonts", "radius"];
const VARIABLES: [(&str, &str); 3] = [("colors", "color"), ("fonts", "font"), ("radius", "radius")];
const SYSTEM: &str = "system";

pub(crate) const SHIPPED_OR_SYSTEM_FONTS: [&str; 5] = [
    "Figtree, \"Figtree Fallback\", system-ui, sans-serif",
    "Arial, Helvetica, sans-serif",
    "Verdana, Geneva, sans-serif",
    "Georgia, \"Times New Roman\", serif",
    "system-ui, sans-serif",
];

const BUY_LABEL: &str = "buy-label";
const BUY_LABEL_TURNS: f64 = 0.6;
const BUY_LABEL_FOLLOWS: &str = "oklch(from var(--color-buy) clamp(";

const WCAG_TEXT: f64 = 4.5;
const WCAG_NON_TEXT: f64 = 3.0;
const FOOTER_TEXT_BEFORE_ITS_OPACITY: f64 = 7.5;

type Pairs = &'static [(f64, &'static str, &'static [&'static str])];

const PAIRS: Pairs = &[
    (
        WCAG_TEXT,
        "foreground",
        &[
            "background",
            "card",
            "muted",
            "identity-wash",
            "review-wash",
            "guarantee-wash",
        ],
    ),
    (
        WCAG_TEXT,
        "muted-foreground",
        &[
            "background",
            "card",
            "muted",
            "identity-wash",
            "review-wash",
        ],
    ),
    (WCAG_TEXT, "subtle", &["background", "card", "muted"]),
    (
        WCAG_TEXT,
        "identity-ink",
        &["background", "card", "muted", "identity-wash"],
    ),
    (
        WCAG_TEXT,
        "card",
        &["foreground", "identity", "sale", "stock-in"],
    ),
    (WCAG_TEXT, "sale", &["background"]),
    (WCAG_TEXT, "stock-in", &["background", "review-wash"]),
    (WCAG_TEXT, "stock-low", &["background", "card"]),
    (WCAG_TEXT, BUY_LABEL, &["buy", "buy-hover"]),
    (
        FOOTER_TEXT_BEFORE_ITS_OPACITY,
        "panel-foreground",
        &["panel", "panel-raised", "panel-deep"],
    ),
    (WCAG_NON_TEXT, "input", &["background", "card"]),
    (WCAG_NON_TEXT, "identity", &["background"]),
    (
        WCAG_NON_TEXT,
        "rating",
        &["background", "card", "muted", "review-wash"],
    ),
];

const CHROME: Pairs = &[(
    WCAG_TEXT,
    "panel-ink",
    &["panel", "panel-raised", "panel-deep"],
)];
const CHROME_WITHOUT_INK: Pairs = &[
    (WCAG_TEXT, "card", &["panel", "panel-raised"]),
    (WCAG_TEXT, "foreground", &["panel-foreground"]),
];

const ONLY_IN: &[(&[&str], Pairs)] = &[
    (
        &["trh"],
        &[
            (WCAG_TEXT, "foreground", &["sale-wash"]),
            (WCAG_TEXT, "muted-foreground", &["sale-wash"]),
            (WCAG_TEXT, "sale", &["sale-wash"]),
        ],
    ),
    (
        &["skolka"],
        &[
            (WCAG_TEXT, "foreground", &["sale-wash"]),
            (WCAG_TEXT, "muted-foreground", &["sale-wash"]),
            (WCAG_TEXT, "identity-ink", &["sale-wash", "guarantee-wash"]),
        ],
    ),
    (
        &["skolka", "volt", "klenot"],
        &[(WCAG_TEXT, "sale", &["card"])],
    ),
    (
        &["rosa", "trh", "skolka"],
        &[(WCAG_TEXT, "sale", &["muted"])],
    ),
];

/// Two colours that meet on a page.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, ToSchema)]
pub struct ContrastPair {
    /// A colour of the look, or `buy-label`: the button's own, `oklch(from <buy> clamp(0, (0.6 - l)
    /// * 1000, 1) 0 0)`, which is black, white or, where it turns, a grey.
    pub text: &'static str,
    /// The colour behind it.
    pub on: &'static str,
    /// The least contrast ratio.
    pub min: f64,
}

fn pairs(tokens: &Value, preset: Option<&str>) -> impl Iterator<Item = ContrastPair> {
    let chrome = if tokens["colors"]["panel-ink"].is_string() {
        CHROME
    } else {
        CHROME_WITHOUT_INK
    };
    let of_the_preset = ONLY_IN
        .iter()
        .filter(move |(presets, _)| preset.is_some_and(|shown| presets.contains(&shown)))
        .flat_map(|(_, pairs)| pairs.iter());
    PAIRS
        .iter()
        .chain(chrome)
        .chain(of_the_preset)
        .flat_map(|(min, text, grounds)| grounds.iter().map(move |on| (*min, *text, *on)))
        .map(|(min, text, on)| ContrastPair { text, on, min })
}

fn color(tokens: &Value, key: &str) -> Option<String> {
    let value = |key: &str| tokens["colors"][key].as_str();
    if key == BUY_LABEL {
        let label = ((BUY_LABEL_TURNS - oklch_lightness(value("buy")?)?) * 1000.0).clamp(0.0, 1.0);
        return to_hex(&format!("oklch({label} 0 0)"));
    }
    value(key).and_then(to_hex)
}

fn unreadable(tokens: &Value, preset: Option<&str>) -> Vec<(ContrastPair, String)> {
    pairs(tokens, preset)
        .filter_map(|pair| {
            let (text, on) = (color(tokens, pair.text)?, color(tokens, pair.on)?);
            let ratio = wcag_contrast(&text, &on);
            (ratio < pair.min).then(|| {
                let ContrastPair { text, on, min } = pair;
                (
                    pair,
                    format!("{text} on {on} is {ratio:.2}:1, below {min}:1"),
                )
            })
        })
        .collect()
}

pub(super) fn readable_with(preset: &str, defaults: &Value, own: &Value) -> (Value, Vec<String>) {
    let mut tokens = defaults.clone();
    for group in GROUPS {
        for (key, value) in own[group].as_object().into_iter().flatten() {
            tokens[group][key] = value.clone();
        }
    }
    let mut left_out = BTreeSet::new();
    loop {
        let hard_to_read: BTreeSet<&str> = unreadable(&tokens, Some(preset))
            .iter()
            .flat_map(|(pair, _)| [pair.text, pair.on])
            .map(|key| if key == BUY_LABEL { "buy" } else { key })
            .filter(|key| {
                let default = &defaults["colors"][*key];
                default.is_string() && tokens["colors"][*key] != *default
            })
            .collect();
        if hard_to_read.is_empty() {
            break;
        }
        for key in hard_to_read {
            tokens["colors"][key] = defaults["colors"][key].clone();
            left_out.insert(format!("colors.{key}"));
        }
    }
    (tokens, left_out.into_iter().collect())
}

pub(super) fn fitting(preset: &str, defaults: &Value, wanted: &Value) -> Value {
    let mut own = Map::new();
    for group in GROUPS {
        let values: Map<String, Value> = wanted[group]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(key, value)| {
                let default = &defaults[group][key.as_str()];
                let text = value.as_str().unwrap_or_default();
                let fonts = || defaults["fonts"].as_object().into_iter().flatten();
                default.is_string()
                    && default != *value
                    && match group {
                        "colors" => in_srgb(text),
                        "fonts" => {
                            SHIPPED_OR_SYSTEM_FONTS.contains(&text)
                                || fonts().any(|(_, font)| font == *value)
                        }
                        _ => false,
                    }
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        own.insert(group.to_owned(), Value::Object(values));
    }
    let own = Value::Object(own);
    let (readable, _) = readable_with(preset, defaults, &own);
    let mut fitting = Map::new();
    for group in GROUPS {
        let mut values = own[group].as_object().cloned().unwrap_or_default();
        values.retain(|key, value| readable[group][key.as_str()] == *value);
        if !values.is_empty() {
            fitting.insert(group.to_owned(), Value::Object(values));
        }
    }
    Value::Object(fitting)
}

fn fit(file: &Value, saved: &Value) -> Value {
    let group = |g: &str| -> Map<String, Value> {
        file[g]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), saved[g].get(k).unwrap_or(v).clone()))
            .collect()
    };
    json!({ "colors": group("colors"), "fonts": group("fonts"), "radius": group("radius") })
}

pub(super) fn with_panel_ink(mut tokens: Value) -> Value {
    let card = tokens["colors"]["card"].clone();
    if card.is_string() && !tokens["colors"]["panel-ink"].is_string() {
        tokens["colors"]["panel-ink"] = card;
    }
    tokens
}

pub(super) fn dress(file: &Value, look: &Value) -> Value {
    fit(file, &with_panel_ink(look.clone()))
}

fn without_control_characters(mut tokens: Value) -> Value {
    for group in GROUPS {
        for (_, value) in tokens[group].as_object_mut().into_iter().flatten() {
            if let Some(text) = value.as_str() {
                let parts: Vec<&str> = text
                    .split(char::is_control)
                    .filter(|part| !part.is_empty())
                    .collect();
                *value = json!(parts.join(" "));
            }
        }
    }
    tokens
}

struct Stored {
    artifact: Option<String>,
    file: Option<Value>,
    saved: Option<(Uuid, Value)>,
}

impl Stored {
    async fn load(tx: &mut TenantTx, revision: Uuid) -> Result<Self, Error> {
        let row = sqlx::query!(
            r#"SELECT t.id AS "artifact?", t.tokens AS "file?", l.id AS "id?", l.tokens AS "saved?"
               FROM theme_revisions r
               LEFT JOIN platform.theme_artifacts t ON t.id = r.artifact_id
               LEFT JOIN LATERAL (SELECT id, tokens FROM theme_looks
                                  WHERE revision_id = r.id ORDER BY number DESC LIMIT 1) l ON true
               WHERE r.id = $1"#,
            revision
        )
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)?;
        Ok(Self {
            artifact: row.artifact,
            saved: row.id.zip(row.saved.map(with_panel_ink)),
            file: row.file.map(without_control_characters),
        })
    }

    fn saved(&self) -> Option<Value> {
        let (_, saved) = self.saved.as_ref()?;
        Some(fit(self.file.as_ref()?, saved))
    }

    fn look(&self) -> Option<Value> {
        self.saved().or_else(|| self.file.clone())
    }
}

pub(crate) async fn saved(tx: &mut TenantTx, revision: Uuid) -> Result<Option<Value>, Error> {
    Ok(Stored::load(tx, revision).await?.saved())
}

pub(crate) async fn of(tx: &mut TenantTx, revision: Uuid) -> Result<Option<Value>, Error> {
    Ok(Stored::load(tx, revision).await?.look())
}

pub(crate) async fn carry_over(
    tx: &mut TenantTx,
    actor: &str,
    from: Uuid,
    to: Uuid,
) -> Result<(), Error> {
    if let Some((_, tokens)) = Stored::load(tx, from).await?.saved {
        insert(tx, actor, to, &tokens).await?;
    }
    Ok(())
}

async fn insert(
    tx: &mut TenantTx,
    actor: &str,
    revision: Uuid,
    tokens: &Value,
) -> Result<(Uuid, i32), Error> {
    let saved = sqlx::query!(
        "INSERT INTO theme_looks (tenant_id, number, revision_id, tokens, created_by)
         SELECT $1, coalesce(max(number), 0) + 1, $2, $3, $4 FROM theme_looks
         RETURNING id, number",
        tx.tenant_id(),
        revision,
        tokens,
        actor
    )
    .fetch_one(&mut **tx)
    .await?;
    Ok((saved.id, saved.number))
}

/// The running A/B test of a whole theme or of a look, which locks the look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ThemeTest {
    pub id: Uuid,
    pub name: String,
    /// It tests another look of the live theme, not another theme version.
    pub look_test: bool,
}

async fn running_theme_test(tx: &mut TenantTx) -> Result<Option<ThemeTest>, Error> {
    Ok(experiments::running(tx).await?.and_then(|e| {
        Some(ThemeTest {
            id: e.id,
            name: e.name,
            look_test: e.theme_arm?.look_test,
        })
    }))
}

/// What an editor of the live look starts from.
#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct LookEditor {
    /// The live theme revision.
    pub revision_id: Uuid,
    /// The saved look that is live; absent while the theme's own values are.
    pub version: Option<Uuid>,
    /// The live `colors`, `fonts` and `radius`.
    #[schema(value_type = std::collections::HashMap<String, std::collections::HashMap<String, String>>)]
    pub tokens: Value,
    /// Font lists that can be chosen besides the live ones.
    pub fonts: Vec<String>,
    /// Pairs with a colour the look does not have are not checked.
    pub contrast: Vec<ContrastPair>,
    pub theme_test: Option<ThemeTest>,
}

pub(super) struct Live {
    revision: Uuid,
    preset: Option<String>,
    stored: Stored,
    look: Value,
}

impl Live {
    pub(super) fn revision(&self) -> Uuid {
        self.revision
    }

    pub(super) fn version(&self) -> Option<Uuid> {
        self.stored.saved.as_ref().map(|(id, _)| *id)
    }

    pub(super) fn look(&self) -> &Value {
        &self.look
    }

    pub(super) fn with(&self, tokens: &Value) -> Value {
        fit(&self.look, tokens)
    }

    pub(super) fn artifact(&self) -> Option<&str> {
        self.stored.artifact.as_deref()
    }

    pub(super) fn changed(&self, wanted: &Value) -> Result<Value, Error> {
        let known = GROUPS.iter().all(|group| {
            let keys = wanted[*group].as_object().into_iter().flatten();
            keys.map(|(key, _)| &self.look[*group][key.as_str()])
                .all(Value::is_string)
        });
        if !known {
            return Err(invalid("invalid_look", "the look has no such value"));
        }
        Ok(self.differing(&allowed(self, &fit(&self.look, wanted))?))
    }

    fn differing(&self, tokens: &Value) -> Value {
        let mut changed = Map::new();
        for group in GROUPS {
            let values: Map<String, Value> = tokens[group]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(key, value)| self.look[group][key.as_str()] != **value)
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect();
            if !values.is_empty() {
                changed.insert(group.to_owned(), Value::Object(values));
            }
        }
        Value::Object(changed)
    }

    pub(super) fn fonts(&self) -> Vec<String> {
        let mut fonts: Vec<String> = Vec::new();
        let built = [self.stored.file.as_ref(), Some(&self.look)];
        let in_use = built
            .into_iter()
            .flatten()
            .filter_map(|tokens| tokens["fonts"].as_object())
            .flat_map(|group| group.values())
            .filter_map(Value::as_str);
        for font in in_use.chain(SHIPPED_OR_SYSTEM_FONTS) {
            if !fonts.iter().any(|f| f == font) {
                fonts.push(font.to_owned());
            }
        }
        fonts
    }
}

async fn shown_preset(tx: &mut TenantTx, revision: Uuid) -> Result<Option<String>, Error> {
    Ok(sqlx::query_scalar!(
        r#"WITH RECURSIVE line AS (
             SELECT id, parent_id, change, preset FROM theme_revisions WHERE id = $1
             UNION ALL
             SELECT r.id, r.parent_id, r.change, r.preset
             FROM line JOIN theme_revisions r ON r.id = line.parent_id
             WHERE line.change NOT IN ('default', 'fork', 'reset', 'preset')
         )
         SELECT preset AS "preset!" FROM line WHERE preset IS NOT NULL"#,
        revision
    )
    .fetch_optional(&mut **tx)
    .await?)
}

async fn live(tx: &mut TenantTx, revision: Option<Uuid>) -> Result<Live, Error> {
    let no_look = || Error::Conflict {
        code: "no_look",
        detail: "the shop has no live theme whose colours can be changed".into(),
    };
    let revision = revision.ok_or_else(no_look)?;
    let stored = Stored::load(tx, revision).await?;
    Ok(Live {
        revision,
        preset: shown_preset(tx, revision).await?,
        look: stored.look().ok_or_else(no_look)?,
        stored,
    })
}

pub(super) async fn live_look(tx: &mut TenantTx) -> Result<Live, Error> {
    let revision = super::active_id(tx).await?;
    live(tx, revision).await
}

pub(crate) async fn has_own(tx: &mut TenantTx) -> Result<bool, Error> {
    match live_look(tx).await {
        Ok(live) => Ok(live.version().is_some()),
        Err(Error::Conflict {
            code: "no_look", ..
        }) => Ok(false),
        Err(e) => Err(e),
    }
}

pub async fn look_editor(tx: &mut TenantTx) -> Result<LookEditor, Error> {
    let live = live_look(tx).await?;
    let contrast = pairs(&live.look, live.preset.as_deref()).collect();
    Ok(LookEditor {
        fonts: live.fonts(),
        revision_id: live.revision,
        version: live.version(),
        tokens: live.look,
        contrast,
        theme_test: running_theme_test(tx).await?,
    })
}

/// How the pages of the live theme use the look.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LookUsage {
    /// Values no page reads, for example `colors.sale-wash`.
    pub unused: Vec<String>,
    /// The text of the buy button does not follow the colour of the button.
    pub fixed_buy_label: bool,
}

pub async fn live_artifact_and_look(tx: &mut TenantTx) -> Result<(Option<String>, Value), Error> {
    let live = live_look(tx).await?;
    Ok((live.stored.artifact, live.look))
}

pub async fn look_usage(
    storage: &Storage,
    artifact: &str,
    look: &Value,
) -> Result<LookUsage, Error> {
    let read = async |path: &str| -> Result<_, Error> {
        let stored = storage.private.get(&object_key(artifact, path)).await?;
        Ok(stored.bytes().await?)
    };
    let manifest: Value = serde_json::from_slice(&read("manifest.json").await?)
        .map_err(|e| Error::Internal(format!("manifest of artifact {artifact}: {e}")))?;
    let mut used = BTreeSet::new();
    let mut fixed_buy_label = true;
    for path in manifest_paths(&manifest) {
        if [".css", ".js", ".mjs"]
            .iter()
            .any(|end| path.ends_with(end))
        {
            let code = read(&path).await?;
            let code = String::from_utf8_lossy(&code);
            used.extend(variables_read(&code));
            fixed_buy_label &= !code.contains(BUY_LABEL_FOLLOWS);
        }
    }
    let mut unused = Vec::new();
    for (group, variable) in VARIABLES {
        for (key, _) in look[group].as_object().into_iter().flatten() {
            if !used.contains(&format!("--{variable}-{key}")) {
                unused.push(format!("{group}.{key}"));
            }
        }
    }
    Ok(LookUsage {
        unused,
        fixed_buy_label,
    })
}

fn variables_read(code: &str) -> impl Iterator<Item = String> {
    code.split("var(").skip(1).map(|after| {
        after
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '-')
            .collect()
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewLook {
    /// `revision_id` and `version` the editor started from; a look published since is not lost.
    pub revision_id: Uuid,
    pub version: Option<Uuid>,
    /// Every value of `colors`, `fonts` and `radius`, changed or not.
    #[schema(value_type = std::collections::HashMap<String, std::collections::HashMap<String, String>>)]
    pub tokens: Value,
}

fn allowed(live: &Live, input: &Value) -> Result<Value, Error> {
    let fonts = live.fonts();
    let live = &live.look;
    let bad = |detail: String| invalid("invalid_look", detail);
    let tokens = archive::validate_tokens(input).map_err(bad)?;
    for group in GROUPS {
        let keys = |t: &Value| -> BTreeSet<String> {
            t[group]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, _)| k.clone())
                .collect()
        };
        if keys(&tokens) != keys(live) {
            return Err(bad(format!(
                "{group}: send exactly the values of the live look"
            )));
        }
    }
    for group in GROUPS {
        for (key, value) in tokens[group].as_object().into_iter().flatten() {
            if value.as_str().is_some_and(|v| v.contains(char::is_control)) {
                return Err(bad(format!("{group}.{key}: no line breaks or tabs")));
            }
        }
    }
    for (key, value) in tokens["colors"].as_object().into_iter().flatten() {
        if *value != live["colors"][key] && !value.as_str().is_some_and(in_srgb) {
            return Err(bad(format!("colors.{key}: {value} is not an sRGB colour")));
        }
    }
    for (key, value) in tokens["fonts"].as_object().into_iter().flatten() {
        if !fonts.iter().any(|f| value == f) {
            return Err(bad(format!("fonts.{key}: choose one of the listed fonts")));
        }
    }
    Ok(tokens)
}

fn check(live: &Live, input: &Value) -> Result<Value, Error> {
    let tokens = allowed(live, input)?;
    let changed = |key: &str| {
        let key = if key == BUY_LABEL { "buy" } else { key };
        tokens["colors"][key] != live.look["colors"][key]
    };
    let refused: Vec<String> = unreadable(&tokens, live.preset.as_deref())
        .into_iter()
        .filter(|(pair, _)| changed(pair.text) || changed(pair.on))
        .map(|(_, why)| why)
        .collect();
    if refused.is_empty() {
        Ok(tokens)
    } else {
        Err(invalid("unreadable_look", refused.join("; ")))
    }
}

async fn lock_active(tx: &mut TenantTx) -> Result<Option<Uuid>, Error> {
    let tenant = tx.tenant_id();
    sqlx::query!("SELECT platform.lock_theme_arms($1)", tenant)
        .execute(&mut **tx)
        .await?;
    Ok(
        sqlx::query_scalar!("SELECT revision_id FROM theme_active FOR UPDATE")
            .fetch_optional(&mut **tx)
            .await?,
    )
}

pub(super) async fn locked(tx: &mut TenantTx) -> Result<Live, Error> {
    let revision = lock_active(tx).await?;
    live(tx, revision).await
}

async fn lock_live(tx: &mut TenantTx) -> Result<Live, Error> {
    let revision = lock_active(tx).await?;
    if let Some(test) = running_theme_test(tx).await? {
        return Err(Error::Conflict {
            code: "theme_test_running",
            detail: format!("the A/B test {} is running; stop it first", test.name),
        });
    }
    live(tx, revision).await
}

async fn go_live(
    tx: &mut TenantTx,
    actor: &str,
    live: &Live,
    tokens: &Value,
) -> Result<(Uuid, i32), Error> {
    if live.stored.saved.is_none() {
        insert(tx, SYSTEM, live.revision, &live.look).await?;
    }
    insert(tx, actor, live.revision, tokens).await
}

fn check_input(live: &Live, input: &NewLook) -> Result<Value, Error> {
    if (input.revision_id, input.version) != (live.revision, live.version()) {
        return Err(Error::Conflict {
            code: "look_changed",
            detail: "the look or the theme changed after the editor read it".into(),
        });
    }
    check(live, &input.tokens)
}

async fn publish_checked(
    tx: &mut TenantTx,
    actor: &str,
    live: &Live,
    tokens: &Value,
) -> Result<Uuid, Error> {
    let (id, number) = go_live(tx, actor, live, tokens).await?;
    let diff = json!({ "number": number });
    audit::record(tx, actor, "look.published", "look", None, &diff).await?;
    Ok(id)
}

pub async fn publish_look(tx: &mut TenantTx, actor: &str, input: &NewLook) -> Result<(), Error> {
    let live = lock_live(tx).await?;
    let tokens = check_input(&live, input)?;
    publish_checked(tx, actor, &live, &tokens).await?;
    Ok(())
}

pub(crate) async fn changed_values(tx: &mut TenantTx, input: &NewLook) -> Result<Value, Error> {
    let live = live_look(tx).await?;
    let tokens = check_input(&live, input)?;
    let changed = live.differing(&tokens);
    if changed == json!({}) {
        return Err(Error::Conflict {
            code: "nothing_to_test",
            detail: "the look is the live one; change a value to test it".into(),
        });
    }
    Ok(changed)
}

pub(crate) async fn live_with(
    tx: &mut TenantTx,
    changed: &Value,
) -> Result<Option<(String, Value)>, Error> {
    let Some(revision) = super::active_id(tx).await? else {
        return Ok(None);
    };
    let stored = Stored::load(tx, revision).await?;
    let look = stored.look().map(|live| fit(&live, changed));
    Ok(stored.artifact.zip(look))
}

pub(crate) async fn check_changed(tx: &mut TenantTx, changed: &Value) -> Result<(), Error> {
    let revision = lock_active(tx).await?;
    let live = live(tx, revision).await?;
    check(&live, &fit(&live.look, changed))?;
    Ok(())
}

pub(crate) async fn publish_changed(
    tx: &mut TenantTx,
    actor: &str,
    changed: &Value,
) -> Result<Uuid, Error> {
    let live = lock_live(tx).await?;
    let tokens = check(&live, &fit(&live.look, changed))?;
    publish_checked(tx, actor, &live, &tokens).await
}

pub async fn restore_look(tx: &mut TenantTx, actor: &str, id: Uuid) -> Result<(), Error> {
    let live = lock_live(tx).await?;
    let from = sqlx::query!("SELECT number, tokens FROM theme_looks WHERE id = $1", id)
        .fetch_optional(&mut **tx)
        .await?
        .ok_or(Error::NotFound)?;
    let (_, number) = go_live(tx, actor, &live, &dress(&live.look, &from.tokens)).await?;
    let diff = json!({ "number": number, "restored": from.number });
    audit::record(tx, actor, "look.restored", "look", None, &diff).await?;
    Ok(())
}

pub(super) async fn step_back(tx: &mut TenantTx, actor: &str, revision: Uuid) -> Result<(), Error> {
    let before = sqlx::query_scalar!(
        "SELECT id FROM theme_looks WHERE revision_id = $1 ORDER BY number DESC OFFSET 1 LIMIT 1",
        revision
    )
    .fetch_optional(&mut **tx)
    .await?
    .ok_or(Error::NotFound)?;
    restore_look(tx, actor, before).await
}

#[derive(Debug, Clone, PartialEq, Serialize, ToSchema)]
pub struct LookVersion {
    pub id: Uuid,
    pub number: i32,
    #[schema(value_type = std::collections::HashMap<String, std::collections::HashMap<String, String>>)]
    pub tokens: Value,
    /// Absent for a look the platform saved and for people who left the team.
    pub author_email: Option<String>,
    pub published_at: DateTime<Utc>,
    pub live: bool,
}

pub async fn look_versions(tx: &mut TenantTx) -> Result<Vec<LookVersion>, Error> {
    Ok(sqlx::query_as!(
        LookVersion,
        r#"SELECT l.id, l.number, l.tokens, l.created_at AS published_at,
                  s.email AS "author_email?",
                  l.number IS NOT DISTINCT FROM
                      (SELECT max(n.number) FROM theme_looks n
                       JOIN theme_active a ON a.revision_id = n.revision_id) AS "live!"
           FROM theme_looks l LEFT JOIN staff_members s ON s.user_id = l.created_by
           ORDER BY l.number DESC LIMIT 50"#
    )
    .fetch_all(&mut **tx)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_is_readable_and_the_default_theme_has_every_colour_of_the_pairs() {
        let presets = include_bytes!("../../../../themes/conversion/src/theme/presets.json");
        let presets: Vec<Value> = serde_json::from_slice(presets).unwrap();
        for preset in presets {
            let key = preset["key"].as_str();
            assert_eq!(unreadable(&preset["tokens"], key), [], "{key:?}");
            let on = |ground: &str, text: &str| {
                pairs(&preset["tokens"], key).any(|pair| (pair.text, pair.on) == (text, ground))
            };
            let tiles = preset["style"]["tile-1"].is_string();
            let label = preset["variants"]["card"] == "tag";
            assert_eq!(on("sale-wash", "foreground"), label || tiles, "{key:?}");
            assert_eq!(on("sale-wash", "identity-ink"), tiles, "{key:?}");
            assert_eq!(on("guarantee-wash", "identity-ink"), tiles, "{key:?}");
        }
        let file = include_bytes!("../../../../themes/conversion/theme.tokens.json");
        let tokens = archive::parse_tokens(file).unwrap();
        for pair in pairs(&tokens, None) {
            assert!(color(&tokens, pair.text).is_some(), "{}", pair.text);
            assert!(color(&tokens, pair.on).is_some(), "{}", pair.on);
        }
        for (_, font) in tokens["fonts"].as_object().unwrap() {
            assert!(SHIPPED_OR_SYSTEM_FONTS.iter().any(|f| font == f), "{font}");
        }
    }

    #[test]
    fn the_ink_on_dark_chrome_is_its_own_colour_and_the_card_in_a_theme_without_one() {
        let refused = |colors: Value| -> Vec<String> {
            let tokens = json!({ "colors": colors });
            unreadable(&tokens, None)
                .into_iter()
                .map(|(_, why)| why)
                .collect()
        };
        let dark = json!({ "card": "#151b27", "panel": "#0f1a2e", "panel-ink": "#ffffff" });
        assert_eq!(refused(dark), [""; 0]);
        let lost = json!({ "card": "#ffffff", "panel": "#0f1a2e", "panel-ink": "#2b3a55" });
        assert_eq!(refused(lost).len(), 1);
        let older = json!({ "card": "#151b27", "panel": "#0f1a2e" });
        assert_eq!(refused(older), ["card on panel is 1.01:1, below 4.5:1"]);
    }

    #[test]
    fn the_buy_button_turns_its_label_where_the_style_sheets_do() {
        let rule = format!("clamp(0, ({BUY_LABEL_TURNS} - l) * 1000, 1)");
        for css in [
            include_str!("../../../../themes/conversion/src/styles/global.css"),
            include_str!("../../../../apps/checkout/src/styles/global.css"),
        ] {
            assert!(css.contains(&rule), "{rule}");
            assert!(css.contains(BUY_LABEL_FOLLOWS));
        }
    }

    #[test]
    fn contrast_is_the_one_the_admin_page_shows() {
        let cases: Vec<(String, String, String, String)> =
            serde_json::from_str(include_str!("contrast-cases.json")).unwrap();
        for (text, on, ratio, screen) in cases {
            let tokens = json!({ "colors": { "buy": on, "text": text } });
            let shown = if text == BUY_LABEL { BUY_LABEL } else { "text" };
            let (a, b) = (
                color(&tokens, shown).unwrap(),
                color(&tokens, "buy").unwrap(),
            );
            assert_eq!(
                format!("{:.2}", wcag_contrast(&a, &b)),
                ratio,
                "{text} on {on}"
            );
            assert_eq!(in_srgb(&on), screen == "screen", "{on}");
        }
    }
}
