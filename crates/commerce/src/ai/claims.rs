use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// A sentence of a kind customers rely on. Nobody has decided whether it is true.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[schema(as = SentenceToCheck)]
pub struct ToCheck {
    pub language: String,
    pub text: String,
}

const KINDS: [&str; 7] = [
    r"[€$£]|\b(?:kč|czk|eur|usd|gbp|pln|zł|huf|korun|cen[ayu]|cien|stoj[ií]|prices?|costs?)\b|\bslev|\bzľav|\bdiscount|\brabat|\bzdarma|\bzadarmo|\bfree of charge|\bgratis|\bkostenlos",
    r"\bsklad(?:em|e|om)\b|\bin stock|\bauf lager|\bdoru[čc]|\bdoprav|\bexped|\bzásil|\bzásiel|\bodešl|\bodes[ií]l|\bodo[sš](?:l|iel)|\brozvo[zn]|\bdeliver|\bshipp|\bships?\b|\bliefer|\bversand|\bdostaw|\bwysył|\bszállít",
    r"\bvrácen|\bvrát|\breturns?\b|\brefund|\brückgab|\bzwrot|\bvisszak|\breklam|\bodstoup|\bodstúp|\bzáru[kčc]|\bgaran|\bguarant|\bwarrant|\bgwaranc",
    r"\bvyroben\w* v|\bvyráb\w* v|\bpůvod|\bpôvod|\bmade in|\borigin\b|\btradi[cč]|\btradition|\bod roku|\bsince\b|\bfounded|\bzaložen",
    r"\bcertif|\bzertif|\bcertyf|\btanúsítv|\biso\b|\bce\b|\batest|\boceněn|\bocenen|\baward|\bbio\b|\borganic|\bekolog|\beko\b|\beco-?|\budržit|\budržat|\bsustainab|\bnachhalt|\bfair ?-?trade|\btestov|\btested",
    r"\bléč|\blieč|\bheal|\bcures?\b|\bzdrav|\bgesund|\bzdrow|\begészség|\bterap|\btherap|\bimunit|\bimmun|\bdermatol|\bhypoal|\balerg|\ballerg|\bbolest|\bpain\b|\bbez lepku|\bbezlep|\bgluten",
    r"\brecenz|\bhodnocen|\bhodnoten|\breview|\brating|\brated|\bbewert|\bopini|\bértékel|\bzákazn|\bcustomers\b|\bobl[íi]ben|\bobľúben|\bbest-?sell|\bnejprodáv|\bnajpredáv",
];

static TO_CHECK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(&format!("(?i){}", KINDS.join("|"))).unwrap_or_else(|_| unreachable!())
});

pub(super) fn to_check<'a>(
    texts: impl IntoIterator<Item = (&'a String, &'a String)>,
) -> Vec<ToCheck> {
    let mut found = Vec::new();
    for (language, text) in texts {
        for sentence in text.lines().flat_map(sentences) {
            let one = ToCheck {
                language: language.clone(),
                text: sentence.to_owned(),
            };
            if TO_CHECK.is_match(sentence) && !found.contains(&one) {
                found.push(one);
            }
        }
    }
    found
}

/// A whole part, in one piece or in groups of three, and a decimal part of one or two digits.
static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(\p{N}{1,3}(?:[ \u{a0}\u{202f}.,]\p{N}{3})+|\p{N}+)(?:[.,](\p{N}{1,2}))?")
        .unwrap_or_else(|_| unreachable!())
});

fn numbers(text: &str) -> BTreeSet<String> {
    let number = |found: Captures<'_>| {
        let whole = found[1]
            .chars()
            .filter(|c| c.is_numeric())
            .collect::<String>();
        let decimal = found
            .get(2)
            .map_or("", |d| d.as_str().trim_end_matches('0'));
        format!("{whole}.{decimal}")
    };
    NUMBER.captures_iter(text).map(number).collect()
}

fn sentences(text: &str) -> Vec<&str> {
    let mut found = Vec::new();
    let mut start = 0;
    let mut ended = false;
    for (at, c) in text.char_indices() {
        if ended && c.is_whitespace() {
            found.push(&text[start..at]);
            start = at;
        }
        ended = matches!(c, '.' | '!' | '?' | '…');
    }
    found.push(&text[start..]);
    let trimmed = found.into_iter().map(str::trim);
    trimmed.filter(|s| !s.is_empty()).collect()
}

pub(super) fn with_own_numbers(own: &str, text: &str, removed: &mut bool) -> String {
    let own = numbers(own);
    let all = sentences(text);
    let kept: Vec<&str> = all
        .iter()
        .copied()
        .filter(|sentence| numbers(sentence).is_subset(&own))
        .collect();
    *removed |= kept.len() < all.len();
    kept.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sentence_with_a_number_the_owner_did_not_write_goes() {
        let keep = |own: &str, text: &str| {
            let mut removed = false;
            (with_own_numbers(own, text, &mut removed), removed)
        };
        let own = "Keramika s dopravou zdarma nad 1500 Kč.";
        assert_eq!(
            keep(own, "Točíme hrnky. Je z 80 % recyklovaná. Vyberte si."),
            ("Točíme hrnky. Vyberte si.".into(), true)
        );
        assert_eq!(keep(own, "Od roku 1998."), (String::new(), true));
        for text in ["Doprava zdarma nad 1500 Kč.", "Free shipping worldwide."] {
            assert_eq!(keep(own, text), (text.into(), false));
        }
        for (own, text) in [
            ("Hrnky od 49 Kč.", "Hrnky od 49,00 Kč."),
            ("Hrnky od 49,90 Kč.", "Mugs from CZK 49.90."),
            ("Hrnky, sada 3\n499 Kč za sadu.", "Sada stojí 499 Kč."),
            (
                "Doprava zdarma nad 1500 Kč.",
                "Free shipping over CZK 1,500.",
            ),
            (
                "Doprava zdarma nad 1 500 Kč.",
                "Doprava zdarma nad 1500 Kč.",
            ),
        ] {
            assert_eq!(keep(own, text), (text.into(), false), "{own}");
        }
        for (own, text) in [
            ("Hrnky od 49,90 Kč.", "Hrnky od 90 Kč."),
            ("Hrnky od 49,90 Kč.", "Hrnky od 49 Kč."),
            ("Hrnky, sada 3\n499 Kč za sadu.", "Sada stojí 3499 Kč."),
            ("Doprava zdarma nad 1 500 Kč.", "Doprava zdarma nad 500 Kč."),
        ] {
            assert_eq!(keep(own, text), (String::new(), true), "{own}");
        }
    }

    #[test]
    fn a_sentence_customers_rely_on_is_marked_and_a_plain_one_is_not() {
        let marked = |text: &str| to_check([(&"cs".to_owned(), &text.to_owned())]);
        for text in [
            "Každý hrnek stojí tři sta korun.",
            "Free shipping worldwide.",
            "Vše je skladem.",
            "Tovar doručujeme na Slovensko.",
            "Odosielame nasledujúci pracovný deň.",
            "Odesíláme druhý den.",
            "Zboží můžete do měsíce vrátit.",
            "Na všechno je záruka.",
            "Vyrobeno v Česku.",
            "Certifikovaná kvalita.",
            "Glazura je zdravotně nezávadná.",
            "Zákazníci nás milují.",
        ] {
            let all = marked(&format!("Každý kus je jiný. {text} Vyberte si."));
            let texts: Vec<_> = all.iter().map(|s| s.text.as_str()).collect();
            assert_eq!(texts, [text]);
        }
        for text in [
            "Ozdoby s hvězdami na stromeček.",
            "Ručne robené šperky zo striebra. Každý kúsok je iný!",
            "Handmade mugs for slow mornings.",
            "Hračky ze dřeva, které vydrží.",
        ] {
            assert_eq!(marked(text), [], "{text}");
        }
    }
}
