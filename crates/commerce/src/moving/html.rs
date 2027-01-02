//! Texts and addresses of the old shop: a link to the old shop becomes a path here (the redirect
//! of the moved page answers it), a picture is named so that it can be copied.

use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use reqwest::Url;

use crate::catalog::MAX_HTML;
use crate::redirects::normalize_path;

/// The old shop's address: host and path without `www.`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OldShop {
    base: Url,
    host: String,
}

/// An address an entity had in the old shop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OldUrl {
    Path(String),
    /// Only a query string tells it from another page (`/?p=12`), and a redirect has no query.
    Query(String),
    /// Of another shop, or not an address.
    Foreign,
}

fn bare(host: &str) -> String {
    let host = host.to_ascii_lowercase();
    host.strip_prefix("www.")
        .map_or(host.clone(), str::to_owned)
}

impl OldShop {
    /// Takes what a person types: `www.example.cz`, `https://example.com/shop/`.
    pub fn parse(typed: &str) -> Option<Self> {
        let typed = typed.trim();
        let with_scheme = match typed.split_once("://") {
            Some(("http" | "https", _)) => typed.to_owned(),
            Some(_) => return None,
            None => format!("https://{typed}"),
        };
        let mut base = Url::parse(&with_scheme).ok()?;
        let host = base.host_str()?.to_owned();
        let named = host.contains('.') || host == "localhost" || base.port().is_some();
        if !named || !base.username().is_empty() || base.password().is_some() {
            return None;
        }
        base.set_query(None);
        base.set_fragment(None);
        let path = format!("{}/", base.path().trim_end_matches('/'));
        base.set_path(&path);
        Some(Self {
            host: bare(&host),
            base,
        })
    }

    /// How the source is stored and shown.
    pub fn address(&self) -> String {
        let port = self.base.port().map_or(String::new(), |p| format!(":{p}"));
        let path = self.base.path().trim_end_matches('/');
        format!("{}{port}{path}", self.host)
    }

    fn resolve(&self, address: &str) -> Option<Url> {
        self.base.join(address.trim()).ok()
    }

    fn owns(&self, url: &Url) -> bool {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some_and(|h| bare(h) == self.host)
    }

    pub fn old_url(&self, address: &str) -> OldUrl {
        let Some(url) = self.resolve(address).filter(|u| self.owns(u)) else {
            return OldUrl::Foreign;
        };
        let path = normalize_path(url.path());
        match url.query().filter(|q| !q.is_empty()) {
            Some(query) => OldUrl::Query(format!("{path}?{query}")),
            None => OldUrl::Path(path),
        }
    }

    /// Safe HTML for the shop and the pictures in it. Too long a text is cut.
    pub fn clean(&self, html: &str) -> Cleaned {
        let cut = html.chars().count() > MAX_HTML - 5_000;
        let html: Cow<'_, str> = if cut {
            html.chars()
                .take(MAX_HTML - 5_000)
                .collect::<String>()
                .into()
        } else {
            html.into()
        };
        let found: Arc<Mutex<Vec<String>>> = Arc::default();
        let (shop, seen) = (self.clone(), found.clone());
        let clean = ammonia::Builder::default()
            .url_schemes(HashSet::from(["http", "https", "mailto", "tel"]))
            .attribute_filter(
                move |element, attribute, value| match (element, attribute) {
                    ("a", "href") => Some(shop.link(value)),
                    ("img", "src") => {
                        let url = shop.resolve(value).filter(|u| u.as_str().len() <= 2000)?;
                        let url =
                            matches!(url.scheme(), "http" | "https").then(|| url.to_string())?;
                        if let Ok(mut seen) = seen.lock()
                            && !seen.contains(&url)
                        {
                            seen.push(url.clone());
                        }
                        Some(url.into())
                    }
                    _ => Some(value.into()),
                },
            )
            .clean(&html)
            .to_string();
        Cleaned {
            html: clean,
            pictures: found.lock().map(|f| f.clone()).unwrap_or_default(),
            cut,
        }
    }

    fn link<'a>(&self, href: &'a str) -> Cow<'a, str> {
        match Url::parse(href) {
            Ok(url) if self.owns(&url) => {
                let query = url.query().map_or(String::new(), |q| format!("?{q}"));
                let fragment = url.fragment().map_or(String::new(), |f| format!("#{f}"));
                format!("{}{query}{fragment}", url.path()).into()
            }
            _ => href.into(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cleaned {
    pub html: String,
    /// Absolute addresses, each once, as they stand in `html`.
    pub pictures: Vec<String>,
    pub cut: bool,
}

/// The words of a text that may hold HTML, one line per block.
pub fn words(html: &str) -> String {
    let broken = [
        "</p>", "<br>", "<br/>", "<br />", "</li>", "</div>", "</h2>", "</h3>",
    ]
    .iter()
    .fold(html.to_owned(), |s, tag| {
        s.replace(tag, &format!("{tag}\n"))
    });
    let bare = ammonia::Builder::empty().clean(&broken).to_string();
    let text = quick_xml::escape::unescape(&bare.replace("&nbsp;", " "))
        .map_or_else(|_| bare.clone(), Cow::into_owned);
    crate::reviews::plain_text(&text, true)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn shop() -> OldShop {
        OldShop::parse("https://www.Hrnky.example/").unwrap()
    }

    #[test]
    fn an_address_is_the_same_shop_however_it_is_typed() {
        for typed in [
            "hrnky.example",
            "www.hrnky.example/",
            " https://hrnky.example/?utm=1#top",
        ] {
            assert_eq!(OldShop::parse(typed).unwrap().address(), "hrnky.example");
        }
        let nested = OldShop::parse("http://example.com/shop/").unwrap();
        assert_eq!(nested.address(), "example.com/shop");
        for bad in [
            "",
            "hrnky",
            "ftp://hrnky.example",
            "https://u:p@hrnky.example",
        ] {
            assert_eq!(OldShop::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn old_addresses_become_paths() {
        let shop = shop();
        let path = |p: &str| OldUrl::Path(p.into());
        assert_eq!(shop.old_url("/hrnek/"), path("/hrnek"));
        assert_eq!(shop.old_url("http://hrnky.example/hrnek"), path("/hrnek"));
        assert_eq!(shop.old_url("/?p=12"), OldUrl::Query("/?p=12".into()));
        assert_eq!(shop.old_url("https://jinde.example/x"), OldUrl::Foreign);
        assert_eq!(shop.old_url("//jinde.example/x"), OldUrl::Foreign);
    }

    #[test]
    fn links_and_pictures_of_the_old_shop_are_ours_to_change() {
        let c = shop().clean(
            r#"<p onclick="x()">Viz <a href="https://www.hrnky.example/pece/?a=1#b">péče</a> a
               <a href="https://jinde.example/">jinde</a>
               <img src="/user/a.jpg" onerror="x()"><img src="data:image/png;base64,AA"><script>x()</script></p>"#,
        );
        assert!(c.html.contains(r#"href="/pece/?a=1#b""#), "{}", c.html);
        assert!(c.html.contains(r#"href="https://jinde.example/""#));
        assert_eq!(c.pictures, ["https://www.hrnky.example/user/a.jpg"]);
        assert!(
            c.html
                .contains(r#"src="https://www.hrnky.example/user/a.jpg""#)
        );
        for bad in ["onclick", "onerror", "script", "data:"] {
            assert!(!c.html.contains(bad), "{bad} in {}", c.html);
        }
        assert!(!c.cut);
        assert!(shop().clean(&"a ".repeat(MAX_HTML)).cut);
    }

    #[test]
    fn a_review_keeps_its_words() {
        assert_eq!(
            words("<p>Skvělý &amp; pevný</p><p>Doporučuji</p>"),
            "Skvělý & pevný\nDoporučuji"
        );
        assert_eq!(words("prostý text"), "prostý text");
    }
}
