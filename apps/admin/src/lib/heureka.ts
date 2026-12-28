import type { Tone } from "@platform/ui";
import type { Schemas } from "./api.ts";

export type HeurekaCountry = Schemas["HeurekaCountry"];
type Status = Schemas["HeurekaOrderStatus"];

export const siteName = (country: HeurekaCountry) => `Heureka.${country}`;

export const programme = (country: HeurekaCountry) =>
  country === "cz" ? "Ověřeno zákazníky" : "Overené zákazníkmi";

export const statusTones: Record<Status, Tone> = {
  waiting: "neutral",
  sending: "neutral",
  refused: "neutral",
  objected: "neutral",
  switched_off: "neutral",
  sent: "success",
  unclear: "warning",
  wrong_key: "error",
  rejected: "error",
};

export const likelyMarket = (
  country: HeurekaCountry,
  markets: Pick<Schemas["Market"], "id" | "country_codes">[],
) => markets.find((m) => m.country_codes.includes(country.toUpperCase()))?.id ?? "";

/** Heureka's terms, 8.8.13, ask for this or a similar wording: https://heureka.group/cs/podminky-pouzivani/vseobecne-obchodni-podminky */
export const PRIVACY_TEXTS: Record<HeurekaCountry, Record<string, string>> = {
  cz: {
    cs: "Vaši spokojenost s nákupem zjišťujeme prostřednictvím e-mailových dotazníků v rámci programu Ověřeno zákazníky, do něhož je náš e-shop zapojen. Dotazník vám zasíláme pokaždé, když u nás nakoupíte, pokud jeho zaslání neodmítnete v pokladně před odesláním objednávky nebo jste dříve neodmítli naše obchodní sdělení ve smyslu § 7 odst. 3 zákona č. 480/2004 Sb., o některých službách informační společnosti. Odmítnout ho můžete i později e-mailem na adresu podpora@heureka.cz, zaslaným z adresy, ze které byla učiněna objednávka, s datem objednávky a názvem našeho e-shopu. Osobní údaje pro zaslání dotazníků zpracováváme na základě našeho oprávněného zájmu (čl. 6 odst. 1 písm. f) GDPR), který spočívá ve zjišťování vaší spokojenosti s nákupem u nás. Pro zasílání dotazníků a vyhodnocování vaší zpětné vazby využíváme zpracovatele, kterým je provozovatel portálu Heureka.cz, společnost Heureka Group a.s., se sídlem Karolinská 706/3, 186 00 Praha 8 – Karlín, IČO: 078 22 774. Předáváme mu vaši e-mailovou adresu, číslo objednávky a informace o zakoupeném zboží. Zpracovatel tyto údaje používá také k vedení seznamu zákazníků, kteří dotazníky odmítli, aby jim už žádný neposlal. Proti zasílání dotazníků můžete kdykoli vznést námitku také pomocí odkazu v e-mailu s dotazníkem. Pokud nám námitku sdělíte jinak, předáme ji i zpracovateli. Po námitce vám dotazník nebudeme dále zasílat; než ji zpracovatel zaeviduje, může vám ale ještě dotazník k dřívější objednávce přijít.",
    en: "We ask how satisfied you were with your purchase through email questionnaires of the Ověřeno zákazníky programme, in which our shop takes part. We send you a questionnaire each time you buy from us, unless you refuse it in the checkout before you place the order or you refused our commercial messages earlier under Section 7(3) of Czech Act No. 480/2004 Coll. You can also refuse it later by writing to podpora@heureka.cz from the address used for the order, with the date of the order and the name of our shop. We process personal data for these questionnaires on the basis of our legitimate interest (Article 6(1)(f) GDPR) in finding out how satisfied you were with your purchase. To send the questionnaires and evaluate your answers we use a processor, the operator of Heureka.cz: Heureka Group a.s., Karolinská 706/3, 186 00 Prague 8 – Karlín, company number 078 22 774. We give it your email address, the order number and information about the goods you bought. The processor also uses these data to keep a list of customers who refused the questionnaires, so that it sends them no more. You can also object at any time through the link in the email with the questionnaire. If you tell us about your objection in another way, we pass it on to the processor. After an objection we will send you no more questionnaires, but one about an earlier order may still reach you until the processor has recorded it.",
  },
  sk: {
    sk: "Vašu spokojnosť s nákupom zisťujeme prostredníctvom e-mailových dotazníkov v rámci programu Overené zákazníkmi, do ktorého je náš e-shop zapojený. Dotazník vám zasielame pri každom nákupe u nás, pokiaľ jeho zaslanie neodmietnete v pokladni pred odoslaním objednávky alebo ste skôr neodmietli naše obchodné oznámenia v súlade s § 116 ods. 14 zákona č. 452/2021 Z. z. o elektronických komunikáciách. Odmietnuť ho môžete aj neskôr e-mailom na adresu podpora@heureka.cz, zaslaným z adresy použitej na zadanie objednávky, s dátumom objednávky a názvom nášho e-shopu. Osobné údaje na zasielanie dotazníkov spracúvame na základe nášho oprávneného záujmu (čl. 6 ods. 1 písm. f) GDPR), ktorý spočíva v zisťovaní vašej spokojnosti s nákupom u nás. Na zasielanie dotazníkov a vyhodnocovanie vašej spätnej väzby využívame sprostredkovateľa, ktorým je prevádzkovateľ portálu Heureka.sk, spoločnosť Heureka Group a.s., so sídlom Karolinská 706/3, 186 00 Praha 8 – Karlín, IČO: 078 22 774. Odovzdávame mu vašu e-mailovú adresu, číslo objednávky a informácie o zakúpenom tovare. Sprostredkovateľ tieto údaje používa aj na vedenie zoznamu zákazníkov, ktorí dotazníky odmietli, aby im už žiadny neposlal. Proti zasielaniu dotazníkov môžete kedykoľvek namietať aj prostredníctvom odkazu v e-maile s dotazníkom. Ak nám námietku oznámite inak, odovzdáme ju aj sprostredkovateľovi. Po námietke vám dotazník už nebudeme posielať; kým ju sprostredkovateľ zaeviduje, môže vám však ešte prísť dotazník k skoršej objednávke.",
    en: "We ask how satisfied you were with your purchase through email questionnaires of the Overené zákazníkmi programme, in which our shop takes part. We send you a questionnaire each time you buy from us, unless you refuse it in the checkout before you place the order or you refused our commercial messages earlier under Section 116(14) of Slovak Act No. 452/2021 Coll. You can also refuse it later by writing to podpora@heureka.cz from the address used for the order, with the date of the order and the name of our shop. We process personal data for these questionnaires on the basis of our legitimate interest (Article 6(1)(f) GDPR) in finding out how satisfied you were with your purchase. To send the questionnaires and evaluate your answers we use a processor, the operator of Heureka.sk: Heureka Group a.s., Karolinská 706/3, 186 00 Prague 8 – Karlín, company number 078 22 774. We give it your email address, the order number and information about the goods you bought. The processor also uses these data to keep a list of customers who refused the questionnaires, so that it sends them no more. You can also object at any time through the link in the email with the questionnaire. If you tell us about your objection in another way, we pass it on to the processor. After an objection we will send you no more questionnaires, but one about an earlier order may still reach you until the processor has recorded it.",
  },
};
