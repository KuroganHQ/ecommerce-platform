use std::collections::BTreeSet;
use std::path::Path;

use regex::Regex;

pub(super) fn rust_sources(dir: &Path, out: &mut Vec<(String, String)>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push((
                path.display().to_string(),
                std::fs::read_to_string(&path).unwrap(),
            ));
        }
    }
}

/// The arguments of the call whose opening parenthesis starts `src`.
pub(super) fn arguments(src: &str) -> Vec<&str> {
    let (mut depth, mut start, mut quoted, mut escaped) = (0, 1, false, false);
    let mut out = Vec::new();
    for (i, c) in src.char_indices() {
        if quoted {
            quoted = escaped || c != '"';
            escaped = !escaped && c == '\\';
            continue;
        }
        match c {
            '"' => quoted = true,
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    out.push(src[start..i].trim());
                    return out;
                }
            }
            ',' if depth == 1 => {
                out.push(src[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    panic!("unbalanced call");
}

#[test]
fn every_action_the_server_writes_is_listed_with_its_area() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut sources = Vec::new();
    for name in ["api", "commerce", "worker"] {
        let dir = crates.join(name).join("src");
        if dir.exists() {
            rust_sources(&dir, &mut sources);
        }
    }
    let call = Regex::new(r"(?:^|[^\w])record\(").unwrap();
    let action = Regex::new(r#""([a-z_]+(?:\.[a-z_]+)+)""#).unwrap();
    let cash_on_delivery = Regex::new(r#"^"(cod_[a-z]+)"$"#).unwrap();

    let mut written = BTreeSet::new();
    for (path, source) in &sources {
        for m in call.find_iter(source) {
            if source[..m.end()].ends_with("fn record(") {
                continue;
            }
            for argument in arguments(&source[m.end() - 1..])
                .into_iter()
                .skip(2)
                .take(2)
            {
                written.extend(action.captures_iter(argument).map(|c| c[1].to_owned()));
                if path.ends_with("payments/cod.rs") {
                    written.extend(
                        cash_on_delivery
                            .captures(argument)
                            .map(|c| format!("order.{}", &c[1])),
                    );
                }
            }
        }
    }

    let listed: Vec<String> = commerce::audit::ACTIONS
        .iter()
        .flat_map(|(_, actions)| actions.iter().map(|a| (*a).to_owned()))
        .collect();
    let unique: BTreeSet<String> = listed.iter().cloned().collect();
    assert_eq!(listed.len(), unique.len(), "an action is listed twice");
    assert_eq!(unique, written);
}
