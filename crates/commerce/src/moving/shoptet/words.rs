//! Words of a Czech or Slovak shop admin that stand for something.

use crate::search::lang::fold;

const COUNTRIES: &[(&str, &[&str])] = &[
    ("AT", &["rakousko", "rakusko", "austria", "osterreich"]),
    ("BE", &["belgie", "belgicko", "belgium"]),
    ("BG", &["bulharsko", "bulgaria"]),
    ("CH", &["svycarsko", "svajciarsko", "switzerland"]),
    ("CY", &["kypr", "cyprus"]),
    (
        "CZ",
        &[
            "ceska republika",
            "cesko",
            "czech republic",
            "czechia",
            "cr",
        ],
    ),
    ("DE", &["nemecko", "germany", "deutschland"]),
    ("DK", &["dansko", "denmark"]),
    ("EE", &["estonsko", "estonia"]),
    ("ES", &["spanelsko", "spain"]),
    ("FI", &["finsko", "finland"]),
    ("FR", &["francie", "francuzsko", "france"]),
    (
        "GB",
        &[
            "velka britanie",
            "velka britania",
            "spojene kralovstvi",
            "united kingdom",
        ],
    ),
    ("GR", &["recko", "grecko", "greece"]),
    ("HR", &["chorvatsko", "croatia"]),
    ("HU", &["madarsko", "hungary", "magyarorszag"]),
    ("IE", &["irsko", "ireland"]),
    ("IT", &["italie", "taliansko", "italy"]),
    ("LT", &["litva", "lithuania"]),
    ("LU", &["lucembursko", "luxembursko", "luxembourg"]),
    ("LV", &["lotyssko", "latvia"]),
    ("MT", &["malta"]),
    ("NL", &["nizozemsko", "holandsko", "netherlands"]),
    ("NO", &["norsko", "norway"]),
    ("PL", &["polsko", "poland", "polska"]),
    ("PT", &["portugalsko", "portugal"]),
    ("RO", &["rumunsko", "romania"]),
    ("SE", &["svedsko", "sweden"]),
    ("SI", &["slovinsko", "slovenia"]),
    (
        "SK",
        &["slovensko", "slovenska republika", "slovakia", "sr"],
    ),
    ("UA", &["ukrajina", "ukraine"]),
    ("US", &["spojene staty", "usa", "united states"]),
];

/// The code of a country written as a name or a code.
pub fn country(v: &str) -> Option<String> {
    let word = fold(v);
    let word = word.trim();
    let named = COUNTRIES.iter().find(|(_, names)| names.contains(&word));
    named.map(|(code, _)| (*code).to_owned()).or_else(|| {
        crate::portability::table::country(v.trim())
            .ok()
            .filter(|c| c != "CR" && c != "SR")
    })
}

/// Whether nothing is left to do in the old shop for an order with this status.
pub fn finished(status: &str) -> bool {
    const DONE: &[&str] = &[
        "vyrizen", "vybaven", "storn", "zrus", "doruc", "dokonc", "ukonc", "uzavr", "vracen",
        "vraten", "complet", "cancel", "deliver",
    ];
    let status = fold(status);
    let undone = status.contains("nevyriz") || status.contains("nevybav");
    !undone && DONE.iter().any(|d| status.contains(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn countries_and_statuses() {
        for (name, code) in [
            ("Česká republika", "CZ"),
            ("Slovensko", "SK"),
            ("sk", "SK"),
            ("ČR", "CZ"),
            ("Německo", "DE"),
        ] {
            assert_eq!(country(name).as_deref(), Some(code), "{name}");
        }
        assert_eq!(country("Atlantida"), None);
        assert!(finished("Vyřízena") && finished("Stornována") && finished("Vybavená"));
        assert!(!finished("Nevyřízena") && !finished("Vyřizuje se") && !finished("Expedována"));
    }
}
