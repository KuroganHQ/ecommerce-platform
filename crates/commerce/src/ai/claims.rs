use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;

const STEMS: &[&str] = &[
    r"[€$£]|\b(?:kč|czk|eur|usd|gbp|pln|zł|huf|ft)\b",
    r"\bslev|\bzľav|\bzlav|\bdiscount|\brabat|\bzniżk|\bkedvezm",
    r"nejlevn|najlacn|\bcheapest|\blowest price|nejnižší cen|najnižš\w* cen|günstigst|najtań|legolcsóbb",
    r"\bzdarma|\bzadarmo|\bfree of charge|\bgratis|\bkostenlos|\bdarmow|\bingyen",
    r"\bsklad(?:em|e|om)\b|\bin stock|\bauf lager|\bna stanie\b|\braktár",
    r"posledn\w+ kus|\blast pieces|\blimitovan|\blimited",
    r"\bdoru[čc]|\bdoprav|\bexped|\bzásil|\bzásiel|\bodes[íi]l|\bodešl|\bodos|\brozvo[zn]|\brozváž",
    r"\bdeliver|\bshipping|\bshipped|\bships\b|\bship\b|\bliefer|\bversand|\bdostaw|\bwysył|\bszállít",
    r"\brecenz|\bhodnocen|\bhodnoten|\breview|\brating|\brated|\bhvězd|\bhviezd|\bstars?\b|\bbewert|\bopini|\bértékel",
    r"\bspokojen\w* zákaz|\bspokojn\w* zákaz|\bzákazn\w* (?:nás|nám|mil|chvál|ľúb|odpor)|\bhappy customers|\bcustomers (?:love|say|trust)",
    r"\bobl[íi]ben|\bobľúben|\bbest-?sell|\bnejprodáv|\bnajpredáv|\bpopular|\bbeliebt",
    r"\bcertif|\bzertif|\bcertyf|\btanúsítv",
    r"\biso\b|\bce\b|\batest",
    r"\boceněn|\bocenen|\baward|\bvyznamen|\bnagrod",
    r"\bbio\b|\bbio-|\borganic|\bekolog|\beko\b|\beco-?|\budržit|\budržat|\bsustainab|\bnachhalt|\bfair ?-?trade",
    r"\btestov|\btested|\bdermatol|\bhypoal|\bantibak",
    r"\bléč|\blieč|\bvyléč|\bvylieč|\buzdrav|\bheal(?:s|ing)?\b|\bcures?\b|\bheil|\bleczn|\bgyógy",
    r"\bzdrav|\bhealth|\bgesund|\bzdrow|\begészség|\bimunit|\bimmun|\bdetox|\bterap|\btherap",
    r"\bbolest|\bpain\b|\bstres|\balerg|\ballerg|\bbez lepku|\bbezlep|\bgluten",
    r"\bzáru[kčc]|\bgarant|\bgaranc|\bguarant|\bwarrant|\bgwaranc",
    r"\bvrácen|\bvrát|\bvráten|\breturns?\b|\brefund|\brückgab|\bzwrot|\bvisszak",
    r"\breklam|\bodstoup|\bodstúp|\bspl[áa]tk|\binstal?lment",
    r"\btradi[cč]|\btradition|\bod roku|\bsince\b|\bfounded|\bzaložen|\bzkušenost|\bskúsenost|\bexperienced",
    r"\bnejlep|\bnajlep|\bthe best\b|\bno\. ?1|\bč\. ?1|\bjedničk|\bbeste[nrs]?\b|\blegjobb",
];

static CLAIMS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    STEMS
        .iter()
        .map(|stem| Regex::new(&format!("(?i){stem}")).unwrap_or_else(|_| unreachable!()))
        .collect()
});

pub(super) struct OwnWords {
    claims: BTreeSet<usize>,
    numbers: BTreeSet<String>,
}

fn claims(text: &str) -> BTreeSet<usize> {
    let found = CLAIMS.iter().enumerate().filter(|(_, r)| r.is_match(text));
    found.map(|(kind, _)| kind).collect()
}

fn numbers(text: &str) -> BTreeSet<String> {
    text.split(|c: char| !c.is_numeric())
        .filter(|n| !n.is_empty())
        .map(str::to_owned)
        .collect()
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

#[derive(Default)]
pub(super) struct Checked {
    pub own: Vec<String>,
    pub removed: bool,
}

impl OwnWords {
    pub(super) fn of<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        let all = texts.into_iter().collect::<Vec<_>>().join("\n");
        Self {
            claims: claims(&all),
            numbers: numbers(&all),
        }
    }
    pub(super) fn keep(&self, text: &str, checked: &mut Checked) -> String {
        let mut kept = Vec::new();
        for sentence in sentences(text) {
            let (claims, numbers) = (claims(sentence), numbers(sentence));
            if !claims.is_subset(&self.claims) || !numbers.is_subset(&self.numbers) {
                checked.removed = true;
                continue;
            }
            if !(claims.is_empty() && numbers.is_empty())
                && !checked.own.iter().any(|own| own == sentence)
            {
                checked.own.push(sentence.to_owned());
            }
            kept.push(sentence);
        }
        kept.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keep(own: &str, text: &str) -> (String, Vec<String>, bool) {
        let mut checked = Checked::default();
        let kept = OwnWords::of([own]).keep(text, &mut checked);
        (kept, checked.own, checked.removed)
    }

    #[test]
    fn a_claim_the_owner_did_not_make_goes_with_its_sentence() {
        let own = "Prodávám ručně točenou keramiku.";
        for claim in [
            "Hrnek stojí 390 Kč.",
            "Máme nejnižší ceny.",
            "Vše je skladem.",
            "Doručíme do druhého dne.",
            "Tovar doručujeme na Slovensko.",
            "Free shipping on everything.",
            "Zákazníci nás milují.",
            "Rated five stars.",
            "Certifikovaná kvalita.",
            "Glazura je zdravotně nezávadná.",
            "Je to zdravé.",
            "Zboží můžete do měsíce vrátit.",
            "Na všechno je záruka.",
            "Točíme od roku 1998.",
            "Je z 80 % recyklovaná.",
            "Najlepšia keramika.",
            "Přírodní bio materiál.",
        ] {
            let text = format!("Každý kus je jiný. {claim} Vyberte si svůj.");
            assert_eq!(
                keep(own, &text),
                ("Každý kus je jiný. Vyberte si svůj.".into(), vec![], true),
                "{claim}"
            );
        }
    }

    #[test]
    fn a_claim_in_the_owners_words_stays_and_is_named() {
        let own = "Keramika s dopravou zdarma nad 1500 Kč.";
        assert_eq!(
            keep(own, "Točíme hrnky. Doprava zdarma nad 1500 Kč."),
            (
                "Točíme hrnky. Doprava zdarma nad 1500 Kč.".into(),
                vec!["Doprava zdarma nad 1500 Kč.".into()],
                false
            )
        );
        assert_eq!(
            keep(own, "Doprava zdarma nad 900 Kč."),
            (String::new(), vec![], true)
        );
    }

    #[test]
    fn plain_words_stay() {
        for text in [
            "Hrnky a misky pro každý den",
            "Ručne robené šperky zo striebra. Každý kúsok je iný!",
            "Handmade mugs for slow mornings.",
            "Hračky ze dřeva, které vydrží.",
        ] {
            assert_eq!(keep("Obchod", text), (text.into(), vec![], false));
        }
    }
}
