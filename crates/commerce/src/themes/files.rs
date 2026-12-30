//! Changes of single files in a theme source: what the AI editor's tools and the code editor may
//! touch. Every path and content is untrusted.

use std::collections::BTreeMap;

use super::archive::{self, MAX_ENTRIES, MAX_EXPANDED_BYTES, TOKENS_FILE};
use super::presets;

pub type Files = BTreeMap<String, Vec<u8>>;

/// One file that is read or written as text.
pub const MAX_TEXT_BYTES: usize = 256 * 1024;

/// A valid archive path under `src/` or `public/`, the tokens file, or a functional check
/// `checks/<name>.spec.ts`. Everything else belongs to the platform.
pub fn check_path(path: &str) -> Result<(), String> {
    if let Some(problem) = archive::path_problem(path) {
        return Err(problem);
    }
    let allowed = path == TOKENS_FILE
        || (path.starts_with("src/") && !presets::is_platform_file(path))
        || path.starts_with("public/")
        || path.strip_prefix("checks/").is_some_and(|name| {
            !name.contains('/') && name.len() > 8 && name.ends_with(".spec.ts")
        });
    if allowed {
        Ok(())
    } else {
        Err(format!(
            "{path:?}: only src/**, public/**, theme.tokens.json and checks/<name>.spec.ts can be used"
        ))
    }
}

/// The file as text, unless it is binary or larger than [`MAX_TEXT_BYTES`].
pub fn text(bytes: &[u8]) -> Option<&str> {
    (bytes.len() <= MAX_TEXT_BYTES)
        .then(|| std::str::from_utf8(bytes).ok())
        .flatten()
        .filter(|text| !text.contains('\0'))
}

pub fn put_text(files: &mut Files, path: &str, content: String) -> Result<(), String> {
    check_path(path)?;
    if content.len() > MAX_TEXT_BYTES {
        return Err(format!(
            "{path}: {} bytes, larger than the 256 kB limit",
            content.len()
        ));
    }
    if content.contains('\0') {
        return Err(format!("{path}: binary content is not allowed"));
    }
    if path == TOKENS_FILE {
        archive::parse_tokens(content.as_bytes()).map_err(|e| format!("{TOKENS_FILE}: {e}"))?;
    }
    put(files, path, content.into_bytes())
}

pub fn put(files: &mut Files, path: &str, bytes: Vec<u8>) -> Result<(), String> {
    check_path(path)?;
    // A path cannot be both a file and a directory.
    let dir = format!("{path}/");
    if files.keys().any(|p| p.starts_with(&dir)) {
        return Err(format!("{path}: is a directory"));
    }
    if let Some(parent) = path
        .match_indices('/')
        .map(|(i, _)| &path[..i])
        .find(|p| files.contains_key(*p))
    {
        return Err(format!("{path}: {parent} is a file"));
    }
    let old = files.get(path).map_or(0, Vec::len) as u64;
    let total: u64 = files.values().map(|b| b.len() as u64).sum::<u64>() - old + bytes.len() as u64;
    if total > MAX_EXPANDED_BYTES {
        return Err("the theme would exceed 50 MB".into());
    }
    if !files.contains_key(path) && files.len() >= MAX_ENTRIES {
        return Err(format!("the theme would exceed {MAX_ENTRIES} files"));
    }
    files.insert(path.to_owned(), bytes);
    Ok(())
}

pub fn remove(files: &mut Files, path: &str) -> Result<(), String> {
    check_path(path)?;
    if !files.contains_key(path) {
        return Err(format!("{path}: no such file"));
    }
    if path == TOKENS_FILE {
        return Err(format!("{path}: a theme cannot be without it"));
    }
    if path
        .strip_prefix("src/sections/")
        .is_some_and(|name| !name.contains('/'))
    {
        return Err(format!(
            "{path}: the shop's home page can use every section type, so its file stays; staff hide or remove a section in the admin"
        ));
    }
    files.remove(path);
    Ok(())
}
