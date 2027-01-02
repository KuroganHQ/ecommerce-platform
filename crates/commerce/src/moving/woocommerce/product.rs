use std::collections::HashSet;

use serde_json::Value;

use super::answer::{id, list, number, picture, text, time, yes};
use super::{note, plain};
use crate::catalog::products::MAX_VARIANTS;
use crate::moving::decimal::Decimal;
use crate::moving::record::{
    At, CategoryRef, Data, Note, Picture, Price, Product, Record, SourceId, Stock, Tracking,
    Variant, Vat, Visibility,
};

/// A row of the old shop that can be bought; `None` among `values` means "any".
pub(super) struct Row {
    pub id: SourceId,
    pub sku: Option<String>,
    pub ean: Option<String>,
    pub values: Vec<Option<String>>,
    pub grams: Option<Decimal>,
    pub price: Option<Price>,
    pub stock: Option<Stock>,
    pub picture: Option<Picture>,
}

pub(super) struct Choice {
    pub name: String,
    pub values: Vec<String>,
}

fn combinations(choices: &[Choice], values: &[Option<String>]) -> Option<Vec<Vec<String>>> {
    let of = |(choice, value): (&Choice, &Option<String>)| match value {
        Some(v) => vec![v.clone()],
        None => choice.values.clone(),
    };
    let axes: Vec<Vec<String>> = choices.iter().zip(values).map(of).collect();
    let count = axes
        .iter()
        .try_fold(1usize, |n, axis| n.checked_mul(axis.len()));
    if count.is_none_or(|n| n > MAX_VARIANTS) {
        return None;
    }
    Some(axes.iter().fold(vec![Vec::new()], |rows, axis| {
        let with =
            |row: &Vec<String>, v: &String| [row.as_slice(), std::slice::from_ref(v)].concat();
        rows.iter()
            .flat_map(|row| axis.iter().map(move |v| with(row, v)))
            .collect()
    }))
}

/// Gives each combination of values to the first row that covers it, as WooCommerce does.
pub(super) fn variants(
    choices: &[Choice],
    rows: Vec<Row>,
    pictures: &mut Vec<Picture>,
    notes: &mut Vec<Note>,
    at: &str,
) -> Vec<Variant> {
    let mut taken = HashSet::new();
    let mut out: Vec<Variant> = Vec::new();
    let mut open = Vec::new();
    for row in rows {
        let any = row.values.iter().position(Option::is_none);
        let all = combinations(choices, &row.values).unwrap_or_default();
        let fresh: Vec<Vec<String>> = all
            .into_iter()
            .filter(|values| !taken.contains(values))
            .collect();
        if fresh.is_empty() || out.len() + fresh.len() > MAX_VARIANTS {
            let code = if fresh.is_empty() {
                "variant_never_offered"
            } else {
                "too_many_variants"
            };
            notes.push(note(code, row.sku.as_deref().or(Some(&row.id)), at));
            continue;
        }
        let image = row.picture.map(|p| {
            let known = pictures.iter().position(|known| known.url == p.url);
            known.unwrap_or_else(|| {
                pictures.push(p);
                pictures.len() - 1
            })
        });
        let stock = row.stock.map(|s| match s.tracking {
            Tracking::Tracked(n) if fresh.len() > 1 => Stock {
                tracking: Tracking::Shared(n),
                ..s
            },
            _ => s,
        });
        open.extend(any.map(|n| choices[n].name.clone()));
        for values in fresh {
            taken.insert(values.clone());
            out.push(Variant {
                id: match any {
                    Some(_) => format!("{}:{}", row.id, values.join("/")),
                    None => row.id.clone(),
                },
                sku: row.sku.clone().filter(|_| any.is_none()),
                ean: row.ean.clone().filter(|_| any.is_none()),
                values,
                grams: row.grams,
                prices: row.price.clone().into_iter().collect(),
                stock: stock.clone(),
                picture: image,
            });
        }
    }
    if let Some(option) = open.first() {
        notes.push(note("any_value", Some(option), at));
    }
    if let [only] = out.as_mut_slice()
        && let Some(stock) = &mut only.stock
        && let Tracking::Shared(n) = stock.tracking
    {
        stock.tracking = Tracking::Tracked(n);
    }
    let shared = |v: &Variant| {
        let tracking = v.stock.as_ref().map(|s| s.tracking);
        matches!(tracking, Some(Tracking::Shared(_)))
    };
    if out.iter().any(shared) {
        notes.push(note("shared_stock", None, at));
    }
    out
}

/// The prices of a row as the shop keeps them.
#[derive(Default)]
pub(super) struct Listed {
    pub regular: Option<Decimal>,
    pub sale: Option<Decimal>,
    pub sale_starts: Option<At>,
    pub sale_ends: Option<At>,
}

impl Listed {
    /// What a customer pays at `now`.
    pub(super) fn price(self, currency: &str, vat: Vat, now: At) -> Option<Price> {
        let runs =
            self.sale_starts.is_none_or(|t| t <= now) && self.sale_ends.is_none_or(|t| now <= t);
        let sale = self.sale.filter(|_| runs);
        Some(Price {
            currency: currency.into(),
            vat,
            amount: sale.or(self.regular)?,
            regular: sale.and(self.regular),
            sale_ends: sale.and(self.sale_ends),
        })
    }
}

/// `quantity` of a counted row, `None` for one that only says whether it is in stock.
pub(super) fn stock(quantity: Option<Tracking>, sold: bool, sell_when_out: bool) -> Stock {
    let zero = || Decimal::parse("0").map_or(Tracking::Unknown, Tracking::Tracked);
    let at_least_zero = |n: Decimal, t: fn(Decimal) -> Tracking| {
        if n.is_negative() { zero() } else { t(n) }
    };
    let tracking = match quantity {
        Some(Tracking::Tracked(n)) => at_least_zero(n, Tracking::Tracked),
        Some(Tracking::Shared(n)) => at_least_zero(n, Tracking::Shared),
        Some(other) => other,
        None if sold => Tracking::Untracked,
        None => zero(),
    };
    Stock {
        tracking,
        sell_when_out,
    }
}

/// What the settings of the shop say about every product.
pub(super) struct Basis<'a> {
    pub locale: &'a str,
    pub currency: &'a str,
    pub grams_per_unit: Option<Decimal>,
    pub now: At,
    pub vat: &'a (dyn Fn(Option<&str>, Option<&str>) -> Vat + Sync),
}

/// `variations` are those of a variable product, all of them.
pub(super) fn record(v: &Value, variations: &[Value], basis: &Basis<'_>) -> Result<Record, Note> {
    let name = plain(&text(v, "name").unwrap_or_default());
    let source = id(v, "id").ok_or_else(|| note("no_id", None, &name))?;
    let kind = text(v, "type").unwrap_or_default();
    if kind != "simple" && kind != "variable" {
        return Err(note("unsupported_type", Some(&kind), &name));
    }
    let status = text(v, "status");
    let published = status.as_deref() == Some("publish");
    let visibility = if text(v, "post_password").is_some() {
        Visibility::Restricted
    } else if published && text(v, "catalog_visibility").as_deref() != Some("hidden") {
        Visibility::Public
    } else {
        Visibility::Hidden
    };
    let mut notes = Vec::new();
    if yes(v, "downloadable") {
        notes.push(note("downloadable", None, &name));
    }
    let of_variants = |a: &&Value| kind == "variable" && yes(a, "variation");
    let mut attributes: Vec<&Value> = list(v, "attributes").iter().collect();
    attributes.sort_by_key(|a| a.get("position").and_then(Value::as_i64));
    let words = |a: &Value| -> Vec<String> {
        let all = list(a, "options").iter().filter_map(Value::as_str);
        all.map(plain).filter(|o| !o.is_empty()).collect()
    };
    let named = |a: &Value| plain(&text(a, "name").unwrap_or_default());
    let choices: Vec<(Choice, &Value)> = attributes
        .iter()
        .filter(|a| of_variants(a))
        .map(|a| {
            let choice = Choice {
                name: named(a),
                values: words(a),
            };
            (choice, *a)
        })
        .collect();
    let parameters = attributes
        .iter()
        .filter(|a| !of_variants(a) && yes(a, "visible"))
        .map(|a| (named(a), words(a).join(", ")))
        .filter(|(name, value)| !name.is_empty() && !value.is_empty())
        .collect();
    let mut pictures: Vec<Picture> = Vec::new();
    for p in list(v, "images").iter().filter_map(picture) {
        if !pictures.iter().any(|known| known.url == p.url) {
            pictures.push(p);
        }
    }
    let rows = if kind == "simple" {
        vec![row(v, v, source.clone(), Vec::new(), basis)]
    } else {
        let mut all: Vec<&Value> = variations.iter().collect();
        all.sort_by_key(|a| a.get("menu_order").and_then(Value::as_i64));
        let (on, off): (Vec<&Value>, Vec<&Value>) = all
            .into_iter()
            .partition(|a| text(a, "status").is_none_or(|s| s == "publish"));
        for variation in off {
            let which = text(variation, "sku").or_else(|| id(variation, "id"));
            notes.push(note("disabled_variant", which.as_deref(), &name));
        }
        on.into_iter()
            .filter_map(|variation| {
                let values = choices
                    .iter()
                    .map(|(_, a)| value_of(variation, a))
                    .collect();
                Some(row(variation, v, id(variation, "id")?, values, basis))
            })
            .collect()
    };
    if rows.is_empty() {
        return Err(note("no_variants", None, &name));
    }
    let choices: Vec<Choice> = choices.into_iter().map(|(choice, _)| choice).collect();
    let variants = variants(&choices, rows, &mut pictures, &mut notes, &name);
    let mut words = super::text(basis.locale, &name, text(v, "slug"));
    words.html = text(v, "description");
    words.brief = text(v, "short_description");
    let brand = list(v, "brands").first().and_then(|b| text(b, "name"));
    let categories = list(v, "categories").iter().filter_map(|c| id(c, "id"));
    Ok(Record {
        id: source,
        old_urls: text(v, "permalink")
            .filter(|_| published)
            .into_iter()
            .collect(),
        notes,
        data: Data::Product(Product {
            texts: vec![words],
            brand: brand.map(|b| plain(&b)),
            visibility,
            categories: categories.map(CategoryRef::Id).collect(),
            parameters,
            options: choices.into_iter().map(|c| c.name).collect(),
            pictures,
            variants,
        }),
    })
}

/// A global attribute is known by its id, one of a single product by its name.
fn value_of(variation: &Value, attribute: &Value) -> Option<String> {
    let name = |a: &Value| text(a, "name").map(|n| n.to_lowercase());
    let same = |a: &&Value| match id(attribute, "id") {
        Some(wanted) => id(a, "id") == Some(wanted),
        None => name(a) == name(attribute),
    };
    let given = list(variation, "attributes").iter().find(same)?;
    text(given, "option").map(|o| plain(&o))
}

fn row(
    v: &Value,
    product: &Value,
    id: SourceId,
    values: Vec<Option<String>>,
    basis: &Basis<'_>,
) -> Row {
    let status = text(v, "tax_status").or_else(|| text(product, "tax_status"));
    let class = text(v, "tax_class").filter(|c| c != "parent");
    let class = class.or_else(|| text(product, "tax_class"));
    let listed = Listed {
        regular: number(v, "regular_price").or_else(|| number(v, "price")),
        sale: number(v, "sale_price"),
        sale_starts: time(v, "date_on_sale_from_gmt"),
        sale_ends: time(v, "date_on_sale_to_gmt"),
    };
    let counted = match v.get("manage_stock") {
        Some(Value::String(s)) if s == "parent" => {
            let n = number(v, "stock_quantity").or_else(|| number(product, "stock_quantity"));
            Some(n.map_or(Tracking::Unknown, Tracking::Shared))
        }
        _ if yes(v, "manage_stock") => {
            let n = number(v, "stock_quantity");
            Some(n.map_or(Tracking::Unknown, Tracking::Tracked))
        }
        _ => None,
    };
    let sold = text(v, "stock_status").as_deref() != Some("outofstock");
    let sell_when_out = matches!(text(v, "backorders").as_deref(), Some("yes" | "notify"));
    let weight = number(v, "weight").or_else(|| number(product, "weight"));
    // WooCommerce fills an empty code of a variation with the product's.
    let own = |key: &str| {
        let inherited =
            |code: &String| !values.is_empty() && text(product, key).as_ref() == Some(code);
        text(v, key).filter(|code| !inherited(code))
    };
    Row {
        id,
        sku: own("sku"),
        ean: own("global_unique_id"),
        values,
        grams: weight
            .filter(|w| !w.is_zero())
            .and_then(|w| w.times(basis.grams_per_unit?)),
        price: listed.price(
            basis.currency,
            (basis.vat)(status.as_deref(), class.as_deref()),
            basis.now,
        ),
        stock: Some(stock(counted, sold, counted.is_some() && sell_when_out)),
        picture: v.get("image").and_then(picture),
    }
}
