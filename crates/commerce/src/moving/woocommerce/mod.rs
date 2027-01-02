//! A WooCommerce shop, read with a read-only key ([`Shop`]) or from the two files its admin
//! exports ([`Export`]): the product CSV and the WordPress export file.

mod answer;
mod content;
mod export;
mod product;
mod sales;
mod shop;
mod site;
mod wxr;

pub use export::{About, Export};
pub use shop::{Access, Shop};

use super::record::{Note, Text};

fn note(code: &str, field: Option<&str>, at: &str) -> Note {
    Note {
        code: code.into(),
        field: field.map(str::to_owned),
        at: at.into(),
    }
}

/// The words of a title WordPress keeps as HTML.
fn plain(html: &str) -> String {
    let text = ammonia::Builder::empty().clean(html).to_string();
    let text = text
        .replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&amp;", "&");
    text.trim().to_owned()
}

fn filled(s: &str) -> Option<String> {
    let s = s.trim();
    (!s.is_empty()).then(|| s.to_owned())
}

fn text(locale: &str, title: &str, slug: Option<String>) -> Text {
    Text {
        locale: locale.into(),
        title: filled(&plain(title)),
        slug,
        ..Text::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_loses_its_markup_and_keeps_its_signs() {
        for (html, words) in [
            ("Hrnky &#038; šálky", "Hrnky & šálky"),
            (
                "Kde n&aacute;s najdete &#8211; mapa",
                "Kde nás najdete – mapa",
            ),
            ("<em>Nové</em>&nbsp;zboží", "Nové zboží"),
            ("Čaj &lt; 100&nbsp;g", "Čaj < 100 g"),
        ] {
            assert_eq!(plain(html), words);
        }
    }
}
