use std::collections::BTreeSet;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use platform::Error;
use platform::db::TenantTx;
use platform::storage::Storage;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;
use uuid::Uuid;

use super::archive::{self, Source};
use super::builder::{CodeProblem, ThemeBuilder};
use super::files::{self, Files};
use super::presets;
use super::revisions::{
    Change, RevisionSummary, active_id, create, open_for_code, revision_source,
};
use crate::plans::{self, Feature};

const MAX_MEDIA_BYTES: usize = 2 * 1024 * 1024;
const MEDIA: [&str; 10] = [
    "png", "jpg", "jpeg", "webp", "avif", "gif", "svg", "ico", "woff", "woff2",
];
const MAX_NOTE_CHARS: usize = 200;
const CHECK_TIMEOUT: Duration = Duration::from_secs(90);

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CodeFile {
    pub path: String,
    pub size: usize,
    /// Belongs to the platform: it can be read, not changed.
    pub locked: bool,
    /// The chosen preset does not show this file.
    pub unused: bool,
    /// `null`: a picture, a font or another file that is not edited as text.
    pub text: Option<String>,
    /// SHA-256 of a file without `text`.
    pub digest: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ThemeCode {
    pub revision: RevisionSummary,
    /// What the files and the live version were when they were read. A save sends it back.
    pub state: String,
    pub items: Vec<CodeFile>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CodeFileContent {
    pub base64: String,
}

/// The new content of one file: `text`, or `base64` for a picture or a font in `public/`.
/// With neither, the file is deleted.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FileChange {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base64: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewCodeVersion {
    pub files: Vec<FileChange>,
    /// What changed, in at most 200 characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// `state` of the files the changes were made in.
    pub state: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct CodeCheck {
    /// Empty: no problem found.
    pub problems: Vec<CodeProblem>,
}

pub async fn theme_code(
    tx: &mut TenantTx,
    storage: &Storage,
    id: Uuid,
) -> Result<ThemeCode, Error> {
    let revision = open_for_code(tx, id).await?;
    let state = state_of(tx, id).await?;
    let source = revision_source(tx, storage, id).await?;
    let unused = presets::hidden_files(&source.files);
    let items = source
        .files
        .iter()
        .map(|(path, bytes)| {
            let text = files::text(bytes);
            CodeFile {
                path: path.clone(),
                size: bytes.len(),
                locked: files::check_path(path).is_err(),
                unused: unused(path),
                digest: text.is_none().then(|| hex::encode(Sha256::digest(bytes))),
                text: text.map(str::to_owned),
            }
        })
        .collect();
    Ok(ThemeCode {
        revision,
        state,
        items,
    })
}

pub async fn code_file(
    tx: &mut TenantTx,
    storage: &Storage,
    id: Uuid,
    path: &str,
) -> Result<CodeFileContent, Error> {
    open_for_code(tx, id).await?;
    let source = revision_source(tx, storage, id).await?;
    let bytes = source.files.get(path).ok_or(Error::NotFound)?;
    Ok(CodeFileContent {
        base64: STANDARD.encode(bytes),
    })
}

pub async fn changed_source(
    tx: &mut TenantTx,
    storage: &Storage,
    id: Uuid,
    changes: Vec<FileChange>,
) -> Result<Source, Error> {
    plans::ensure_feature(tx, Feature::ThemeCode).await?;
    open_for_code(tx, id).await?;
    let mut source = revision_source(tx, storage, id).await?;
    apply(&mut source.files, changes)?;
    Ok(source)
}

pub async fn save_code(
    tx: &mut TenantTx,
    storage: &Storage,
    actor: &str,
    id: Uuid,
    input: NewCodeVersion,
) -> Result<RevisionSummary, Error> {
    let note = input.note.as_deref().map(str::trim).unwrap_or_default();
    if note.chars().count() > MAX_NOTE_CHARS {
        return Err(Error::Field {
            code: "too_long",
            detail: format!("at most {MAX_NOTE_CHARS} characters"),
            field: "note".into(),
        });
    }
    if input.state != state_of(tx, id).await? {
        return Err(Error::Conflict {
            code: "theme_changed",
            detail: "another version or look was published since these files were read".into(),
        });
    }
    let source = changed_source(tx, storage, id, input.files).await?;
    if source == revision_source(tx, storage, id).await? {
        return Err(Error::Validation {
            code: "nothing_changed",
            detail: "the files are the same as in the version".into(),
        });
    }
    let mut revision = create(tx, storage, actor, Change::Code, Some(id), &source, None).await?;
    if !note.is_empty() {
        sqlx::query!(
            "UPDATE theme_revisions SET note = $2 WHERE id = $1",
            revision.id,
            note
        )
        .execute(&mut **tx)
        .await?;
        revision.note = Some(note.to_owned());
    }
    Ok(revision)
}

async fn state_of(tx: &mut TenantTx, id: Uuid) -> Result<String, Error> {
    let look = sqlx::query_scalar!(
        "SELECT max(number) FROM theme_looks WHERE revision_id = $1",
        id
    )
    .fetch_one(&mut **tx)
    .await?;
    let live = active_id(tx).await?.unwrap_or_default();
    Ok(format!("{live}:{}", look.unwrap_or_default()))
}

fn apply(files: &mut Files, changes: Vec<FileChange>) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    let mut problems = Vec::new();
    let (deleted, written): (Vec<_>, Vec<_>) = changes
        .into_iter()
        .partition(|c| c.text.is_none() && c.base64.is_none());
    for change in deleted.into_iter().chain(written) {
        let path = change.path.clone();
        let done = if seen.insert(path.clone()) {
            write(files, change)
        } else {
            Err(format!("{path}: listed more than once"))
        };
        problems.extend(done.err());
    }
    if problems.is_empty() {
        return Ok(());
    }
    Err(Error::Validation {
        code: "invalid_files",
        detail: problems.join("\n"),
    })
}

fn write(files: &mut Files, change: FileChange) -> Result<(), String> {
    let path = &change.path;
    match (change.text, change.base64) {
        (None, None) => files::remove(files, path),
        (Some(text), None) => files::put_text(files, path, text),
        (None, Some(base64)) => {
            let extension = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
            let known = extension.is_some_and(|e| MEDIA.contains(&e.as_str()));
            if !path.starts_with("public/") || !known {
                return Err(format!(
                    "{path}: only pictures and fonts in public/ can be uploaded"
                ));
            }
            let bytes = STANDARD
                .decode(base64)
                .map_err(|_| format!("{path}: not base64"))?;
            if bytes.len() > MAX_MEDIA_BYTES {
                return Err(format!("{path}: larger than 2 MB"));
            }
            files::put(files, path, bytes)
        }
        (Some(_), Some(_)) => Err(format!("{path}: both text and base64")),
    }
}

static CHECKING: Mutex<BTreeSet<Uuid>> = Mutex::new(BTreeSet::new());

struct OnlyCheckOfShop(Uuid);

impl OnlyCheckOfShop {
    fn start(tenant: Uuid) -> Option<Self> {
        let mut running = CHECKING.lock().unwrap_or_else(PoisonError::into_inner);
        running.insert(tenant).then(|| Self(tenant))
    }
}

impl Drop for OnlyCheckOfShop {
    fn drop(&mut self) {
        let mut running = CHECKING.lock().unwrap_or_else(PoisonError::into_inner);
        running.remove(&self.0);
    }
}

pub async fn check_code(
    builder: &ThemeBuilder,
    tenant: Uuid,
    source: Source,
) -> Result<CodeCheck, Error> {
    let _running = OnlyCheckOfShop::start(tenant).ok_or(Error::Conflict {
        code: "check_in_progress",
        detail: "another check of this shop's code is still running".into(),
    })?;
    let answer = builder
        .quick_check(archive::write(&source), CHECK_TIMEOUT)
        .await
        .map_err(|e| Error::Unavailable(format!("the code check did not run: {e}")))?;
    Ok(CodeCheck {
        problems: answer.problems,
    })
}
