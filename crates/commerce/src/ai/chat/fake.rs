use serde_json::{Value, json};

use crate::themes::ai_edit::fake::data_block;

fn tools(calls: &[(&str, Value)]) -> Value {
    let content: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(i, (name, input))| {
            json!({ "type": "tool_use", "id": format!("toolu_fake_{name}_{i}"), "name": name,
                    "input": input })
        })
        .collect();
    json!({ "stop_reason": "tool_use", "content": content })
}

fn say(text: &str) -> Value {
    json!({ "stop_reason": "end_turn", "content": [{ "type": "text", "text": text }] })
}

fn results(message: &Value) -> Vec<Value> {
    message["content"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["is_error"] != true)
        .filter_map(|b| data_block(b["content"].as_str()?))
        .collect()
}

fn target(words: &str, source: &Value) -> &'static str {
    let named = [
        ("angli", "en"),
        ("english", "en"),
        ("sloven", "sk"),
        ("slovak", "sk"),
    ]
    .into_iter()
    .chain([("češtin", "cs"), ("czech", "cs")])
    .find(|(name, _)| words.contains(name));
    match named {
        Some((_, locale)) => locale,
        None if source == "sk" => "cs",
        None => "sk",
    }
}

fn price_change(message: &str) -> Option<&str> {
    const VERBS: [&str; 11] = [
        "raise", "lower", "increase", "decrease", "reduce", "zvyš", "zvýš", "sniž", "zdraž",
        "zlevn", "zlevň",
    ];
    message
        .split(". ")
        .map(|sentence| sentence.trim().trim_end_matches('.'))
        .find(|sentence| {
            let asks = sentence
                .to_lowercase()
                .split_whitespace()
                .take(2)
                .any(|word| VERBS.iter().any(|v| word.starts_with(v)));
            asks && sentence.contains('%')
        })
}

pub fn agent(messages: &[Value]) -> Value {
    let asked = messages
        .iter()
        .rposition(|m| m["role"] == "user" && m["content"].is_string());
    let Some(asked) = asked else {
        return say("?");
    };
    let data = messages[asked]["content"]
        .as_str()
        .and_then(data_block)
        .unwrap_or_default();
    let message = data["message"].as_str().unwrap_or_default();
    let words = message.to_lowercase();
    let has = |any: &[&str]| any.iter().any(|w| words.contains(w));
    let czech = words.chars().any(|c| "ěščřžýáíéůúťďň".contains(c));
    let answer = |cs: &str, en: &str| say(if czech { cs } else { en });
    let done: Vec<Vec<Value>> = messages[asked + 1..]
        .iter()
        .filter(|m| m["role"] == "user")
        .map(results)
        .collect();
    let open = &data["open_page"];

    if has(&[
        "theme", "design", "colour", "color", "vzhled", "šablon", "barv",
    ]) {
        return match done.len() {
            0 => tools(&[("admin_pages", json!({ "link": ["theme"] }))]),
            _ => answer(
                "Vzhled obchodu se mění na stránce Šablona. Napište tam, co chcete upravit.",
                "The shop's design is changed on the Theme page. Describe there what you want to change.",
            ),
        };
    }
    let text = if has(&["seo"]) {
        Some("seo")
    } else if has(&["translat", "přelož", "prelož", "překlad"]) {
        Some("translate")
    } else if has(&["description", "popis"]) {
        Some("product_description")
    } else {
        None
    };
    if let Some(kind) = text
        && open["page"] == "products"
        && open["id"].is_string()
    {
        return match done.len() {
            0 => tools(&[("get_product", json!({ "id": open["id"] }))]),
            1 => match done[0].first() {
                Some(p) => tools(&[(
                    "create_proposal",
                    json!({ "kind": kind, "entity_type": "product",
                            "entity_id": open["id"], "locale": p["texts"][0]["locale"],
                            "target_locales": if kind == "translate" {
 vec![target(&words, &p["texts"][0]["locale"])]
 } else {
 vec![]
 },
                            "tone": "neutral", "length": "medium" }),
                )]),
                None => answer("Produkt jsem nenašel.", "I could not find the product."),
            },
            _ if done[1].is_empty() => answer(
                "Návrh textu se nepodařilo připravit.",
                "I could not prepare the text.",
            ),
            _ => answer(
                "Připravil jsem návrh textu. Nic se nezmění, dokud ho neschválíte.",
                "I prepared the text. Nothing changes until you approve it.",
            ),
        };
    }
    if let Some(change) = price_change(message) {
        return match done.len() {
            0 => tools(&[("create_bulk_plan", json!({ "prompt": change }))]),
            _ if done[0].is_empty() => answer(
                "Hromadnou změnu se nepodařilo připravit.",
                "I could not prepare the bulk change.",
            ),
            _ => answer(
                "Připravil jsem hromadnou změnu cen. Nic se nezmění, dokud ji neschválíte.",
                "I prepared a bulk price change. Nothing changes until you approve it.",
            ),
        };
    }
    if has(&["ship", "odeslat", "odeslán", "expedo"]) {
        return match done.len() {
            0 => tools(&[
                ("list_orders", json!({ "status": "confirmed" })),
                ("list_orders", json!({ "status": "processing" })),
                ("admin_pages", json!({ "link": ["orders"] })),
            ]),
            _ => {
                let numbers: Vec<&str> = done[0]
                    .iter()
                    .flat_map(|r| r["orders"].as_array().into_iter().flatten())
                    .filter_map(|o| o["number"].as_str())
                    .collect();
                let list = numbers.join(", ");
                if numbers.is_empty() {
                    answer(
                        "Žádná objednávka nečeká na odeslání.",
                        "No orders are waiting to be shipped.",
                    )
                } else {
                    answer(
                        &format!("Objednávky k odeslání ({}): {list}.", numbers.len()),
                        &format!("Orders to ship ({}): {list}.", numbers.len()),
                    )
                }
            }
        };
    }
    answer(
        "Jsem ukázkový asistent. Zeptejte se na objednávky k odeslání, popis, SEO nebo překlad otevřeného produktu, změnu cen v procentech nebo vzhled obchodu.",
        "I am the demo assistant. Ask about orders to ship, the description, SEO texts or translation of the open product, a price change in percent or the shop's design.",
    )
}
