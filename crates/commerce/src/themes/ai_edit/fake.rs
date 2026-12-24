use serde_json::{Value, json};

/// Where the note goes: right after the opening `<Base …>` tag of the home page.
pub const PAGE: &str = "src/pages/index.astro";
pub const CHECK: &str = "checks/ai-edit.spec.ts";
/// The note's marker attribute (the functional check looks for it).
pub const MARKER: &str = "data-ai-edit";

fn tool(turn: usize, i: usize, name: &str, input: Value) -> Value {
    json!({ "type": "tool_use", "id": format!("toolu_fake_{turn}_{i}"), "name": name, "input": input })
}

fn tools(turn: usize, calls: Vec<(&str, Value)>) -> Value {
    let content: Vec<Value> = std::iter::once(json!({ "type": "text", "text": "Working on it." }))
        .chain(
            calls
                .into_iter()
                .enumerate()
                .map(|(i, (n, input))| tool(turn, i, n, input)),
        )
        .collect();
    json!({ "stop_reason": "tool_use", "content": content })
}

fn done(text: &str) -> Value {
    json!({ "stop_reason": "end_turn", "content": [{ "type": "text", "text": text }] })
}

pub(crate) fn data_block(text: &str) -> Option<Value> {
    let (_, rest) = text.split_once("<data>\n")?;
    let (json, _) = rest.rsplit_once("\n</data>")?;
    serde_json::from_str(json).ok()
}

/// The `<data>` block of the first user message.
fn first_data(messages: &[Value]) -> Value {
    messages
        .first()
        .and_then(|m| {
            let content = &m["content"];
            data_block(content.as_str().or(content[0]["text"].as_str())?)
        })
        .unwrap_or_default()
}

/// The merchant's request.
fn request(messages: &[Value]) -> String {
    first_data(messages)["request"]
        .as_str()
        .unwrap_or_default()
        .to_owned()
}

/// Says which earlier requests and reference pictures arrived, if any.
fn context_seen(messages: &[Value]) -> String {
    let earlier = first_data(messages)["earlier"]
        .as_array()
        .map_or(0, Vec::len);
    let references = messages
        .first()
        .and_then(|m| m["content"].as_array())
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "image" && b["source"]["key"].is_string())
        .count();
    let mut seen = String::new();
    if earlier > 0 {
        seen.push_str(&format!(" Earlier requests seen: {earlier}."));
    }
    if references > 0 {
        seen.push_str(&format!(" Reference pictures seen: {references}."));
    }
    seen
}

fn last_result(messages: &[Value]) -> (String, bool) {
    let block = messages
        .last()
        .and_then(|m| m["content"].as_array())
        .and_then(|c| c.iter().rfind(|b| b["type"] == "tool_result"));
    let text = block
        .and_then(|b| b["content"].as_str().or(b["content"][0]["text"].as_str()))
        .unwrap_or_default();
    let refused = block.is_some_and(|b| b["is_error"] == true);
    let check_failed = text.starts_with(super::CHECK_FAILED);
    (text.to_owned(), refused || check_failed)
}

fn pictures_seen(messages: &[Value]) -> usize {
    messages
        .iter()
        .filter_map(|m| m["content"].as_array())
        .flatten()
        .filter_map(|b| b["content"].as_array())
        .flatten()
        .filter(|b| b["type"] == "image" && b["source"]["key"].is_string())
        .count()
}

/// The note's text: the request, whitespace collapsed, at most 120 characters.
pub fn note_text(request: &str) -> String {
    let text = request.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("AI edit: {}", text.chars().take(120).collect::<String>())
}

/// A JS string literal that is also safe inside an Astro template expression.
fn js_string(s: &str) -> String {
    serde_json::to_string(s)
        .unwrap_or_else(|_| "\"\"".into())
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('{', "\\u007b")
        .replace('}', "\\u007d")
}

pub fn base_line(page: &str) -> Option<&str> {
    page.split_inclusive('\n')
        .find(|l| l.trim_start().starts_with("<Base ") && l.trim_end().ends_with('>'))
}

fn note_line(note: &str) -> String {
    format!(
        "  <p class=\"container-shop mt-4 text-sm text-muted-foreground\" {MARKER}>{{{}}}</p>\n",
        js_string(note)
    )
}

pub fn with_note(base_line: &str, note: &str) -> String {
    format!("{base_line}{}", note_line(note))
}

/// The note of an earlier edit, which a new one replaces.
fn earlier_note(page: &str) -> Option<&str> {
    page.split_inclusive('\n').find(|l| l.contains(MARKER))
}

pub fn check_spec(note: &str) -> String {
    format!(
        "import {{ expect, test }} from \"@playwright/test\";\n\n\
         test(\"the AI edit note is on the home page\", async ({{ page }}) => {{\n  \
         await page.goto(\"/\");\n  \
         await expect(page.locator(\"[{MARKER}]\")).toHaveText({});\n\
         }});\n",
        js_string(note)
    )
}

const PLAIN_NOTE: &str = "AI edit";

fn check_failed(messages: &[Value]) -> bool {
    match messages.last().and_then(|m| m["content"].as_str()) {
        Some(told) => data_block(told).is_some_and(|d| d["failures"].is_array()),
        None => last_result(messages).1,
    }
}

/// The scripted agent: one step per assistant turn so far.
pub fn agent(messages: &[Value]) -> Value {
    let turn = messages.iter().filter(|m| m["role"] == "assistant").count();
    match turn {
        0 => tools(turn, vec![("read_file", json!({ "path": PAGE }))]),
        1 => {
            let (page, failed) = last_result(messages);
            let note = note_text(&request(messages));
            match base_line(&page).filter(|_| !failed) {
                Some(line) if page.contains(&with_note(line, &note)) => {
                    done("The home page already shows this note, so there is nothing to change.")
                }
                Some(line) => {
                    let (old, new) = match earlier_note(&page) {
                        Some(earlier) => (earlier, note_line(&note)),
                        None => (line, with_note(line, &note)),
                    };
                    tools(
                        turn,
                        vec![
                            (
                                "replace_in_file",
                                json!({ "path": PAGE, "old_text": old, "new_text": new }),
                            ),
                            (
                                "write_file",
                                json!({ "path": CHECK, "content": check_spec(&note) }),
                            ),
                        ],
                    )
                }
                None => done(
                    "The home page has no <Base> layout line to anchor the change; nothing was changed.",
                ),
            }
        }
        2 => tools(turn, vec![("quick_check", json!({}))]),
        3 => tools(turn, vec![("run_checks", json!({}))]),
        _ if !check_failed(messages) => done(&format!(
            "Added a note with your request to the home page and a functional check that finds it. All checks passed. Pictures seen: {}.{}",
            pictures_seen(messages),
            context_seen(messages)
        )),
        _ => {
            let shown = |note: &str| format!("{MARKER}>{{{}}}</p>", js_string(note));
            let plain = shown(PLAIN_NOTE);
            let repaired = messages.iter().any(|m| {
                m["content"].as_array().is_some_and(|c| {
                    c.iter()
                        .any(|b| b["input"]["new_text"].as_str() == Some(&plain))
                })
            });
            if repaired {
                return done("The checks failed; the demo agent repairs a change only once.");
            }
            let note = note_text(&request(messages));
            tools(
                turn,
                vec![
                    (
                        "replace_in_file",
                        json!({ "path": PAGE, "old_text": shown(&note), "new_text": plain }),
                    ),
                    (
                        "write_file",
                        json!({ "path": CHECK, "content": check_spec(PLAIN_NOTE) }),
                    ),
                    ("run_checks", json!({})),
                ],
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_is_escaped_for_astro_and_ts() {
        let note = note_text("Add {evil} </p><script>x</script>\n  \"quoted\"");
        assert_eq!(
            note,
            "AI edit: Add {evil} </p><script>x</script> \"quoted\""
        );
        let page =
            "---\nconst a = 1;\n---\n\n<Base shop={shop} seo={home.seo}>\n  <h1>x</h1>\n</Base>\n";
        let base = base_line(page).unwrap();
        assert_eq!(base, "<Base shop={shop} seo={home.seo}>\n");
        let noted = with_note(base, &note);
        let line = noted.lines().nth(1).unwrap();
        assert!(
            line.starts_with("  <p class=") && line.ends_with("</p>"),
            "{line}"
        );
        assert!(!line.contains("<script") && !line.contains("{evil}"));
        assert_eq!(line.matches('{').count(), 1);
        assert!(base_line("<h1>no layout</h1>\n").is_none());
        let spec = check_spec(&note);
        assert!(spec.contains("toHaveText(\"AI edit: Add \\u007bevil\\u007d"));
    }

    #[test]
    fn reads_the_request_from_the_data_block() {
        let first = json!({"role": "user", "content": platform::ai::user_content("Do it.", &json!({"request": "a <b> c"}))});
        assert_eq!(request(&[first]), "a <b> c");
    }
}
