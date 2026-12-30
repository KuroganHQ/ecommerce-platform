use std::collections::BTreeMap;
use std::sync::LazyLock;

use serde_json::{Value, json};
use utoipa::ToSchema;

use crate::search::query::Suggestions;
use crate::storefront::content::{BlogIndex, BlogPost, CmsPage};
use crate::storefront::pages::{HomePage, ListingPage, Recommendations, ShopModel};
use crate::storefront::product::ProductPage;

struct Method {
    name: &'static str,
    returns: String,
    types: BTreeMap<String, String>,
}

fn returns<T: ToSchema>(name: &'static str) -> Method {
    let returned = T::name().into_owned();
    let mut schemas = vec![(returned.clone(), T::schema())];
    T::schemas(&mut schemas);
    Method {
        name,
        returns: returned,
        types: schemas
            .into_iter()
            .map(|(name, schema)| (name, type_text(&json!(schema))))
            .collect(),
    }
}

fn returns_or_null<T: ToSchema>(name: &'static str) -> Method {
    Method {
        returns: format!("{} | null", T::name()),
        ..returns::<T>(name)
    }
}

static METHODS: LazyLock<Vec<Method>> = LazyLock::new(|| {
    vec![
        returns::<ShopModel>("shop"),
        returns::<HomePage>("home"),
        returns_or_null::<ListingPage>("category"),
        returns_or_null::<ProductPage>("product"),
        returns::<ListingPage>("search"),
        returns::<Suggestions>("suggest"),
        returns::<Recommendations>("recommendations"),
        returns_or_null::<CmsPage>("cms"),
        returns_or_null::<BlogIndex>("blog"),
        returns_or_null::<BlogPost>("blogPost"),
    ]
});

const COMPONENTS: &str = "components";
const GUIDE: &str = include_str!("components.md");

pub fn methods() -> Vec<&'static str> {
    let methods = METHODS.iter().map(|m| m.name);
    methods.chain([COMPONENTS]).collect()
}

pub fn describe(asked: &[String]) -> Value {
    let mut returned = BTreeMap::new();
    let mut types = BTreeMap::new();
    for method in METHODS.iter().filter(|m| asked.iter().any(|a| a == m.name)) {
        returned.insert(method.name, &method.returns);
        types.extend(&method.types);
    }
    let mut said = json!({ "methods": returned, "types": types });
    if asked.iter().any(|a| a == COMPONENTS) {
        said[COMPONENTS] = json!(GUIDE);
    }
    said
}

fn type_text(schema: &Value) -> String {
    let join = |parts: &Value, by: &str| {
        let parts: Vec<String> = parts
            .as_array()
            .into_iter()
            .flatten()
            .map(type_text)
            .collect();
        parts.join(by)
    };
    if let Some(reference) = schema["$ref"].as_str() {
        return reference.rsplit('/').next().unwrap_or_default().to_owned();
    }
    if schema["allOf"].is_array() {
        return join(&schema["allOf"], " & ");
    }
    for any in ["oneOf", "anyOf"] {
        if schema[any].is_array() {
            return join(&schema[any], " | ");
        }
    }
    if let Some(values) = schema["enum"].as_array() {
        let values: Vec<String> = values.iter().map(Value::to_string).collect();
        return values.join(" | ");
    }
    if let Some(types) = schema["type"].as_array() {
        let types: Vec<String> = types
            .iter()
            .map(|t| {
                let mut one = schema.clone();
                one["type"] = t.clone();
                type_text(&one)
            })
            .collect();
        return types.join(" | ");
    }
    match (schema["type"].as_str(), schema["properties"].as_object()) {
        (Some("array"), _) => format!("({})[]", type_text(&schema["items"])),
        (_, Some(fields)) => {
            let required = |name: &str| {
                schema["required"]
                    .as_array()
                    .is_some_and(|r| r.iter().any(|f| f == name))
            };
            let fields: Vec<String> = fields
                .iter()
                .map(|(name, field)| {
                    let optional = if required(name) { "" } else { "?" };
                    format!("{name}{optional}: {}", type_text(field))
                })
                .collect();
            format!("{{ {} }}", fields.join("; "))
        }
        (_, None) if schema["additionalProperties"].is_object() => format!(
            "{{ [key: string]: {} }}",
            type_text(&schema["additionalProperties"])
        ),
        (Some(simple), None) => simple.to_owned(),
        (None, None) => "unknown".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guide_to_components_shows_an_example_that_the_build_takes() {
        assert!(describe(&["home".into()]).get(COMPONENTS).is_none());
        let said = describe(&[COMPONENTS.into()]);
        let guide = said[COMPONENTS].as_str().unwrap();
        let (_, rest) = guide.split_once("```json\n").unwrap();
        let (example, _) = rest.split_once("```").unwrap();
        let example = serde_json::from_str(example).unwrap();
        crate::components::parse("opening-hours", &example).unwrap();
    }

    const SDK: &str = include_str!("../../../../../packages/storefront-sdk/src/server.ts");
    const SDK_TYPES: &str = include_str!("../../../../../packages/storefront-sdk/src/types.ts");

    fn schema_of(sdk_type: &str) -> &'static str {
        let (_, rest) = SDK_TYPES
            .split_once(&format!("export type {sdk_type} = S[\""))
            .unwrap();
        rest.split_once('"').unwrap().0
    }

    fn sdk_methods() -> BTreeMap<&'static str, String> {
        let (_, body) = SDK.rsplit_once("\n  return {\n").unwrap();
        let (body, _) = body.split_once("\n  };\n").unwrap();
        let mut out = BTreeMap::new();
        let mut method = "";
        for line in body.lines() {
            if let Some((name, _)) = line.trim_start().split_once(": (") {
                method = name;
            }
            let call = ["get<", "required<"]
                .iter()
                .find_map(|c| line.split_once(c));
            if let Some((ty, _)) = call.and_then(|(_, rest)| rest.split_once('>')) {
                let or_null = if line.contains("get<") { " | null" } else { "" };
                out.insert(method, format!("{}{or_null}", schema_of(ty)));
            }
        }
        out
    }

    #[test]
    fn covers_every_method_of_the_theme_sdk() {
        let described = METHODS.iter().map(|m| (m.name, m.returns.clone()));
        assert_eq!(described.collect::<BTreeMap<_, _>>(), sdk_methods());
    }

    #[test]
    fn every_type_a_page_names_is_described() {
        let types: BTreeMap<_, _> = METHODS.iter().flat_map(|m| m.types.clone()).collect();
        assert!(types["HomePage"].contains("featured: (ProductCard)[]"));
        assert!(types["VariantView"].contains("options: { [key: string]: string }"));
        assert!(types["ProductPage"].contains("delivery_estimate?: DeliveryEstimate | null"));
        for (name, text) in &types {
            for word in text.split(|c: char| !c.is_ascii_alphanumeric()) {
                let named = word.starts_with(|c: char| c.is_ascii_uppercase());
                let quoted = text.contains(&format!("\"{word}\""));
                assert!(
                    !named || quoted || types.contains_key(word),
                    "{name} names {word}, which is not described"
                );
            }
        }
    }
}
