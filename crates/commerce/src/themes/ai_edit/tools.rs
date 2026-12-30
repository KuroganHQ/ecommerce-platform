//! The agent's file tools over an in-memory workspace (spec §12.3, A6). Every input is model
//! output, i.e. untrusted: paths are validated like archive entries and restricted to the
//! theme-owned parts of the contract, contents must be UTF-8 text within size limits. The
//! workspace is a path → bytes map written out as regular files only, so links cannot exist.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::{Value, json};

use super::page_data;
use crate::themes::archive::{self, MAX_ENTRIES, MAX_EXPANDED_BYTES, TOKENS_FILE};
use crate::themes::presets;

/// One file the agent may read or write.
pub const MAX_FILE_BYTES: usize = 256 * 1024;
/// Entries one `list_files` answer carries.
const MAX_LISTED: usize = 1_000;

const PAGES: [&str; 3] = ["home", "category", "product"];

/// The tool definitions sent on every turn (stable order and text: part of the cached prefix).
pub fn definitions() -> Value {
    let path = json!({
        "type": "string",
        "description": "Relative path, e.g. src/pages/index.astro"
    });
    json!([
        {
            "name": "list_files",
            "description": "Lists the editable theme files (path and size in bytes) under a directory prefix. Use an empty prefix for everything: src/, public/, checks/ and theme.tokens.json.",
            "strict": true,
            "input_schema": {
                "type": "object",
                "properties": { "prefix": { "type": "string", "description": "Directory prefix such as src/components/, or empty" } },
                "required": ["prefix"],
                "additionalProperties": false
            }
        },
        {
            "name": "read_file",
            "description": "Returns the full text of one theme file. Binary files (fonts, images) cannot be read. A file you have already and that did not change is not sent again.",
            "strict": true,
            "input_schema": {
                "type": "object",
                "properties": { "path": path },
                "required": ["path"],
                "additionalProperties": false
            }
        },
        {
            "name": "write_file",
            "description": "Creates or replaces one text file with the complete new content (not a patch). Allowed: src/**, public/**, theme.tokens.json, and functional checks at checks/<name>.spec.ts. At most 256 kB.",
            "strict": true,
            "input_schema": {
                "type": "object",
                "properties": {
                    "path": path,
                    "content": { "type": "string", "description": "The complete file content" }
                },
                "required": ["path", "content"],
                "additionalProperties": false
            }
        },
        {
            "name": "replace_in_file",
            "description": "Replaces one piece of a text file and leaves the rest as it is. `old_text` must be copied exactly from the file, whitespace included, and occur in it exactly once. Prefer this over write_file for a change to an existing file. The same paths and limits as write_file.",
            "strict": true,
            "input_schema": {
                "type": "object",
                "properties": {
                    "path": path,
                    "old_text": { "type": "string", "description": "The exact text to replace, with enough around it to be unique" },
                    "new_text": { "type": "string", "description": "What stands there afterwards" }
                },
                "required": ["path", "old_text", "new_text"],
                "additionalProperties": false
            }
        },
        {
            "name": "delete_file",
            "description": "Deletes one theme file. Files right in src/sections/ cannot be deleted; a component in src/sections/custom/ can, both its files together.",
            "strict": true,
            "input_schema": {
                "type": "object",
                "properties": { "path": path },
                "required": ["path"],
                "additionalProperties": false
            }
        },
        {
            "name": "quick_check",
            "description": "Runs only the contract lint and the type check (astro check) on the current files. Takes a few seconds and does not use up a check run. Returns passed, or every problem found.",
            "strict": true,
            "input_schema": {
                "type": "object",
                "properties": {},
                "required": [],
                "additionalProperties": false
            }
        },
        {
            "name": "run_checks",
            "description": "Starts with quick_check and stops there when it finds a problem, which uses up no check run. Then builds the current files in the platform sandbox and runs every gate except Lighthouse: build, JS size, page-model calls, axe, the purchase smoke test and your functional checks in checks/*.spec.ts on a preview of the shop. This takes about a minute and uses up one check run. Returns passed or failed with the reasons, and pictures of `page` on a phone and a computer; see_pages has those of the other pages. Requires at least one functional check you wrote for this change, unless it only adds or changes files in src/sections/custom/.",
            "strict": true,
            "input_schema": {
                "type": "object",
                "properties": { "page": {
                    "type": "string",
                    "enum": PAGES,
                    "description": "The page the change shows on; for a change of every page the one it changes most"
                } },
                "required": ["page"],
                "additionalProperties": false
            }
        },
        {
            "name": "see_pages",
            "description": "Returns the pictures of the last checked version for the given pages, each on a phone and a computer. Free. Use it when the change can show on a page whose pictures you do not have.",
            "strict": true,
            "input_schema": {
                "type": "object",
                "properties": { "pages": { "type": "array", "items": { "type": "string", "enum": PAGES } } },
                "required": ["pages"],
                "additionalProperties": false
            }
        },
        {
            "name": "page_data",
            "description": "Says what methods of `storefront(Astro.request)` return, with the fields of every type. Free. Use it before a page or component reads a field that the theme does not read there yet.",
            "strict": true,
            "input_schema": {
                "type": "object",
                "properties": { "methods": { "type": "array", "items": { "type": "string", "enum": page_data::methods() } } },
                "required": ["methods"],
                "additionalProperties": false
            }
        }
    ])
}

/// What a tool call answers (`tool_result` content) and whether it failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub content: String,
    pub is_error: bool,
    pub picture_keys: Vec<String>,
}

impl Outcome {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: false,
            picture_keys: Vec::new(),
        }
    }

    pub fn err(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            is_error: true,
            picture_keys: Vec::new(),
        }
    }
}

/// Whether the agent may touch `path`: a valid archive path under `src/` or `public/`, the
/// tokens file, or a functional check `checks/<name>.spec.ts`.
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ListInput {
    prefix: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PathInput {
    path: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteInput {
    path: String,
    content: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReplaceInput {
    path: String,
    old_text: String,
    new_text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CheckInput {
    page: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PagesInput {
    pages: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MethodsInput {
    methods: Vec<String>,
}

fn parse<T: serde::de::DeserializeOwned>(input: &Value) -> Result<T, Outcome> {
    serde_json::from_value(input.clone()).map_err(|e| Outcome::err(format!("invalid input: {e}")))
}

fn known(asked: &[String], known: &[&str]) -> Result<(), Outcome> {
    if !asked.is_empty() && asked.iter().all(|a| known.contains(&a.as_str())) {
        return Ok(());
    }
    Err(Outcome::err(format!(
        "invalid input: choose from {}",
        known.join(", ")
    )))
}

pub(super) fn page_to_check(input: &Value) -> Result<Vec<String>, Outcome> {
    let pages = vec![parse::<CheckInput>(input)?.page];
    known(&pages, &PAGES)?;
    Ok(pages)
}

pub(super) fn pages_to_see(input: &Value) -> Result<Vec<String>, Outcome> {
    let pages = parse::<PagesInput>(input)?.pages;
    known(&pages, &PAGES)?;
    Ok(pages)
}

pub(super) fn page_data(input: &Value) -> Result<Outcome, Outcome> {
    let methods = parse::<MethodsInput>(input)?.methods;
    known(&methods, &page_data::methods())?;
    Ok(Outcome::ok(page_data::describe(&methods).to_string()))
}

/// Runs a file tool on `files`. The checks are not file tools (the loop runs them).
pub fn run(files: &mut BTreeMap<String, Vec<u8>>, name: &str, input: &Value) -> Outcome {
    let result = match name {
        "list_files" => parse::<ListInput>(input).map(|i| list(files, &i.prefix)),
        "read_file" => parse::<PathInput>(input).map(|i| read(files, &i.path)),
        "write_file" => parse::<WriteInput>(input).map(|i| write(files, &i.path, i.content)),
        "replace_in_file" => parse::<ReplaceInput>(input).map(|i| replace(files, &i)),
        "delete_file" => parse::<PathInput>(input).map(|i| delete(files, &i.path)),
        other => Err(Outcome::err(format!("unknown tool {other:?}"))),
    };
    result.unwrap_or_else(|e| e)
}

pub(super) fn list(files: &BTreeMap<String, Vec<u8>>, prefix: &str) -> Outcome {
    let hidden = presets::hidden_files(files);
    let entries: Vec<String> = files
        .iter()
        .filter(|(p, _)| p.starts_with(prefix) && check_path(p).is_ok() && !hidden(p))
        .map(|(p, b)| format!("{p}\t{}", b.len()))
        .collect();
    if entries.is_empty() {
        return Outcome::ok(format!("no files under {prefix:?}"));
    }
    let more = entries.len().saturating_sub(MAX_LISTED);
    let mut out = entries
        .into_iter()
        .take(MAX_LISTED)
        .collect::<Vec<_>>()
        .join("\n");
    if more > 0 {
        out.push_str(&format!("\n… {more} more; use a narrower prefix"));
    }
    Outcome::ok(out)
}

/// Binary or oversized files are opaque to the agent: it can neither read, replace nor delete
/// them (it could not inspect what it destroys).
fn opaque(path: &str, bytes: &[u8]) -> Option<Outcome> {
    if bytes.len() > MAX_FILE_BYTES {
        return Some(Outcome::err(format!(
            "{path}: {} bytes, larger than the 256 kB limit",
            bytes.len()
        )));
    }
    match std::str::from_utf8(bytes) {
        Ok(text) if !text.contains('\0') => None,
        _ => Some(Outcome::err(format!(
            "{path}: binary file ({} bytes), cannot be read or changed",
            bytes.len()
        ))),
    }
}

fn read(files: &BTreeMap<String, Vec<u8>>, path: &str) -> Outcome {
    if let Err(e) = check_path(path) {
        return Outcome::err(e);
    }
    let Some(bytes) = files.get(path) else {
        return Outcome::err(format!("{path}: no such file"));
    };
    opaque(path, bytes).unwrap_or_else(|| Outcome::ok(String::from_utf8_lossy(bytes)))
}

fn write(files: &mut BTreeMap<String, Vec<u8>>, path: &str, content: String) -> Outcome {
    if let Err(e) = check_path(path) {
        return Outcome::err(e);
    }
    if content.len() > MAX_FILE_BYTES {
        return Outcome::err(format!(
            "{path}: {} bytes, larger than the 256 kB limit",
            content.len()
        ));
    }
    if content.contains('\0') {
        return Outcome::err(format!("{path}: binary content is not allowed"));
    }
    if let Some(refused) = files.get(path).and_then(|b| opaque(path, b)) {
        return refused;
    }
    if path == TOKENS_FILE
        && let Err(e) = archive::parse_tokens(content.as_bytes())
    {
        return Outcome::err(format!("{TOKENS_FILE}: {e}"));
    }
    // A path cannot be both a file and a directory.
    let dir = format!("{path}/");
    if files.keys().any(|p| p.starts_with(&dir)) {
        return Outcome::err(format!("{path}: is a directory"));
    }
    if let Some(parent) = path
        .match_indices('/')
        .map(|(i, _)| &path[..i])
        .find(|p| files.contains_key(*p))
    {
        return Outcome::err(format!("{path}: {parent} is a file"));
    }
    let old = files.get(path).map_or(0, Vec::len) as u64;
    let total: u64 =
        files.values().map(|b| b.len() as u64).sum::<u64>() - old + content.len() as u64;
    if total > MAX_EXPANDED_BYTES {
        return Outcome::err("the theme would exceed 50 MB");
    }
    if !files.contains_key(path) && files.len() >= MAX_ENTRIES {
        return Outcome::err(format!("the theme would exceed {MAX_ENTRIES} files"));
    }
    let bytes = content.into_bytes();
    let n = bytes.len();
    let created = files.insert(path.to_owned(), bytes).is_none();
    Outcome::ok(format!(
        "{} {path} ({n} bytes)",
        if created { "created" } else { "wrote" }
    ))
}

fn replace(files: &mut BTreeMap<String, Vec<u8>>, input: &ReplaceInput) -> Outcome {
    let ReplaceInput {
        path,
        old_text,
        new_text,
    } = input;
    let current = read(files, path);
    if current.is_error {
        return current;
    }
    if old_text.is_empty() {
        return Outcome::err(format!("{path}: old_text is empty"));
    }
    let text = current.content;
    let found = text
        .char_indices()
        .filter(|(i, _)| text[*i..].starts_with(old_text.as_str()))
        .count();
    match found {
        1 => write(files, path, text.replacen(old_text.as_str(), new_text, 1)),
        0 => Outcome::err(format!(
            "{path}: old_text was not found; copy it exactly from read_file, whitespace included"
        )),
        n => Outcome::err(format!(
            "{path}: old_text occurs {n} times; include more of the text around it"
        )),
    }
}

/// The components of the theme: a pair of files each.
pub(super) const COMPONENTS_DIR: &str = "src/sections/custom/";

fn delete(files: &mut BTreeMap<String, Vec<u8>>, path: &str) -> Outcome {
    if let Err(e) = check_path(path) {
        return Outcome::err(e);
    }
    let Some(bytes) = files.get(path) else {
        return Outcome::err(format!("{path}: no such file"));
    };
    if let Some(refused) = opaque(path, bytes) {
        return refused;
    }
    if path.starts_with("src/sections/") && !path.starts_with(COMPONENTS_DIR) {
        return Outcome::err(format!(
            "{path}: the shop's home page can use every section type, so its file stays; staff hide or remove a section in the admin"
        ));
    }
    files.remove(path);
    Outcome::ok(format!("deleted {path}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws() -> BTreeMap<String, Vec<u8>> {
        BTreeMap::from([
            (
                "src/pages/index.astro".to_owned(),
                b"<h1>Hi</h1>\n".to_vec(),
            ),
            (
                "src/fonts/a.woff2".to_owned(),
                vec![0x77, 0x4f, 0x46, 0x32, 0, 0xff],
            ),
            ("package.json".to_owned(), b"{}".to_vec()),
            ("README.md".to_owned(), b"# x".to_vec()),
        ])
    }

    fn call(files: &mut BTreeMap<String, Vec<u8>>, name: &str, input: Value) -> Outcome {
        run(files, name, &input)
    }

    #[test]
    fn paths_stay_inside_the_theme_contract() {
        for ok in [
            "src/pages/index.astro",
            "public/robots.txt",
            "theme.tokens.json",
            "checks/size-guide.spec.ts",
        ] {
            assert!(check_path(ok).is_ok(), "{ok}");
        }
        for bad in [
            "../etc/passwd",
            "src/../package.json",
            "/src/a.astro",
            "src\\a.astro",
            "src/./a.astro",
            "src//a.astro",
            "package.json",
            "astro.config.mjs",
            "README.md",
            "checks/a.ts",
            "checks/.spec.ts",
            "checks/sub/a.spec.ts",
            "node_modules/x/index.js",
            "srcx/a.astro",
            "",
        ] {
            assert!(check_path(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn reads_text_only_within_scope() {
        let mut f = ws();
        let r = call(
            &mut f,
            "read_file",
            json!({"path": "src/pages/index.astro"}),
        );
        assert_eq!(r, Outcome::ok("<h1>Hi</h1>\n"));
        assert!(
            call(&mut f, "read_file", json!({"path": "src/fonts/a.woff2"}))
                .content
                .contains("binary")
        );
        assert!(call(&mut f, "read_file", json!({"path": "package.json"})).is_error);
        assert!(call(&mut f, "read_file", json!({"path": "src/nope.astro"})).is_error);
        assert!(
            call(
                &mut f,
                "read_file",
                json!({"path": "src/pages/index.astro", "x": 1})
            )
            .is_error
        );
        assert!(call(&mut f, "read_file", json!({})).is_error);
        f.insert("src/big.txt".into(), vec![b'a'; MAX_FILE_BYTES + 1]);
        assert!(call(&mut f, "read_file", json!({"path": "src/big.txt"})).is_error);
    }

    #[test]
    fn lists_only_editable_files() {
        let mut f = ws();
        let r = call(&mut f, "list_files", json!({"prefix": ""}));
        assert_eq!(r.content, "src/fonts/a.woff2\t6\nsrc/pages/index.astro\t12");
        assert!(!call(&mut f, "list_files", json!({"prefix": "public/"})).is_error);
    }

    #[test]
    fn lists_only_the_variants_the_theme_shows() {
        let mut f = ws();
        for path in [
            "public/presets/a.webp",
            "src/fonts/OFL-A.txt",
            "src/theme/presets.json",
            "src/variants/header/bar.astro",
            "src/variants/header/centered.astro",
            "src/variants/home/panels/hero.astro",
            "src/variants/home/shelves/hero.astro",
        ] {
            f.insert(path.into(), b"x".to_vec());
        }
        let active = json!({
            "preset": "a", "variants": { "header": "centered", "home": "panels" },
            "style": {}, "overrides": {}
        });
        f.insert("src/theme/active.json".into(), active.to_string().into());
        let r = call(&mut f, "list_files", json!({"prefix": "src/variants/"}));
        assert_eq!(
            r.content,
            "src/variants/header/centered.astro\t1\nsrc/variants/home/panels/hero.astro\t1"
        );
        for unused in ["src/theme/", "public/presets/", "src/fonts/OFL-"] {
            let r = call(&mut f, "list_files", json!({ "prefix": unused }));
            assert!(r.content.starts_with("no files"), "{r:?}");
        }
        let write = json!({"path": "src/theme/active.json", "content": "{}"});
        assert!(call(&mut f, "write_file", write).is_error);
    }

    #[test]
    fn a_theme_without_presets_keeps_its_own_theme_folder() {
        let mut f = ws();
        f.insert("src/theme/colors.ts".into(), b"x".to_vec());
        f.insert("public/presets/a.webp".into(), b"x".to_vec());
        for own in ["src/theme/", "public/presets/"] {
            let r = call(&mut f, "list_files", json!({ "prefix": own }));
            assert!(r.content.starts_with(own), "{r:?}");
        }
        let write = json!({"path": "src/theme/colors.ts", "content": "y"});
        assert!(!call(&mut f, "write_file", write).is_error);
    }

    #[test]
    fn writes_are_validated() {
        let mut f = ws();
        let r = call(
            &mut f,
            "write_file",
            json!({"path": "src/components/Note.astro", "content": "<p>x</p>\n"}),
        );
        assert_eq!(
            r,
            Outcome::ok("created src/components/Note.astro (9 bytes)")
        );
        assert!(
            !call(
                &mut f,
                "write_file",
                json!({"path": "checks/note.spec.ts", "content": "test"})
            )
            .is_error
        );
        for (path, content) in [
            ("package.json", "{}"),
            ("../x", "x"),
            ("src/pages/index.astro/x", "x"),
            ("src/pages", "x"),
            ("src/a.astro", "a\0b"),
            (
                "theme.tokens.json",
                "{\"colors\": {\"x\": \"url(//evil)\"}}",
            ),
            ("theme.tokens.json", "nope"),
        ] {
            let r = call(
                &mut f,
                "write_file",
                json!({"path": path, "content": content}),
            );
            assert!(r.is_error, "{path}: {r:?}");
        }
        let big = "a".repeat(MAX_FILE_BYTES + 1);
        assert!(
            call(
                &mut f,
                "write_file",
                json!({"path": "src/big.txt", "content": big})
            )
            .is_error
        );
        assert!(call(&mut f, "write_file", json!({"path": "src/x.astro"})).is_error);
        assert_eq!(f.get("package.json").map(Vec::as_slice), Some(&b"{}"[..]));
    }

    #[test]
    fn a_replacement_follows_the_rules_of_a_write() {
        let mut f = ws();
        f.insert("theme.tokens.json".into(), b"{\"colors\": {}}".to_vec());
        f.insert("src/a.txt".into(), b"aaa".to_vec());
        f.insert("src/end.txt".into(), "é.".into());
        let before = f.clone();
        for (path, old, new, why) in [
            ("package.json", "{}", "{ }", "only src/**"),
            ("../x", "a", "b", "../x"),
            ("src/none.astro", "a", "b", "no such file"),
            ("src/fonts/a.woff2", "w", "b", "binary"),
            ("src/pages/index.astro", "", "b", "empty"),
            ("src/pages/index.astro", "Hi", "\0", "binary"),
            ("src/a.txt", "aa", "b", "2 times"),
            (
                "theme.tokens.json",
                "{}",
                "{\"x\": \"url(//evil)\"}",
                "theme.tokens.json",
            ),
        ] {
            let r = call(
                &mut f,
                "replace_in_file",
                json!({"path": path, "old_text": old, "new_text": new}),
            );
            assert!(r.is_error && r.content.contains(why), "{path}: {r:?}");
        }
        assert_eq!(f, before);
        f.insert("src/full.txt".into(), {
            let mut full = vec![b'a'; MAX_FILE_BYTES - 1];
            full.push(b'b');
            full
        });
        let grown = json!({"path": "src/full.txt", "old_text": "b", "new_text": "bb"});
        assert!(call(&mut f, "replace_in_file", grown).is_error);
        let r = call(
            &mut f,
            "replace_in_file",
            json!({"path": "src/end.txt", "old_text": "é.", "new_text": "è!"}),
        );
        assert!(!r.is_error, "{r:?}");
        assert_eq!(f["src/end.txt"], "è!".as_bytes());
    }

    #[test]
    fn a_home_page_section_can_change_its_look_but_not_go() {
        let mut f = ws();
        let path = "src/sections/hero.astro";
        let written = call(
            &mut f,
            "write_file",
            json!({"path": path, "content": "<h1>{title}</h1>"}),
        );
        assert!(!written.is_error, "{written:?}");
        let refused = call(&mut f, "delete_file", json!({ "path": path }));
        assert!(refused.is_error && refused.content.contains("in the admin"));
        assert!(f.contains_key(path));

        let own = "src/sections/custom/logo-strip.astro";
        f.insert(own.to_owned(), b"<ul></ul>".to_vec());
        let deleted = call(&mut f, "delete_file", json!({ "path": own }));
        assert!(!deleted.is_error, "{deleted:?}");
        assert!(!f.contains_key(own));
    }

    #[test]
    fn deletes_within_scope() {
        let mut f = ws();
        assert!(
            !call(
                &mut f,
                "delete_file",
                json!({"path": "src/pages/index.astro"})
            )
            .is_error
        );
        assert!(!f.contains_key("src/pages/index.astro"));
        assert!(call(&mut f, "delete_file", json!({"path": "package.json"})).is_error);
        assert!(call(&mut f, "delete_file", json!({"path": "src/none"})).is_error);
        // Binary and oversized files cannot be replaced or deleted either.
        assert!(call(&mut f, "delete_file", json!({"path": "src/fonts/a.woff2"})).is_error);
        let r = call(
            &mut f,
            "write_file",
            json!({"path": "src/fonts/a.woff2", "content": "x"}),
        );
        assert!(r.is_error && r.content.contains("binary"), "{r:?}");
        f.insert("src/big.txt".into(), vec![b'a'; MAX_FILE_BYTES + 1]);
        assert!(call(&mut f, "delete_file", json!({"path": "src/big.txt"})).is_error);
        assert!(
            call(
                &mut f,
                "write_file",
                json!({"path": "src/big.txt", "content": "x"})
            )
            .is_error
        );
        assert_eq!(f.get("src/fonts/a.woff2").map(Vec::len), Some(6));
        assert!(call(&mut f, "rm_rf", json!({})).is_error);
    }
}
