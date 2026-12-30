import { readFileSync } from "node:fs";

const messages = new URL(
  "../../crates/commerce/src/storefront/messages/cs.json",
  import.meta.url,
);

export const shop = {
  name: "Ukázka",
  locale: "cs",
  base_path: "",
  messages: JSON.parse(readFileSync(messages, "utf8")),
};

export const photo = (name, alt = "") => {
  const src = `/demo/${name}.jpg`;
  return { src, srcset: `${src} 960w`, srcset_webp: "", srcset_fallback: "", width: 960, height: 1200, alt };
};

const link = (label) => ({ label, href: "/" });
const product = (name, picture, price) => ({
  id: name,
  slug: "x",
  name,
  images: [photo(picture)],
  swatches: [],
  price: { amount: 0, currency: "CZK", formatted: price },
  price_varies: false,
  stock: "in_stock",
  badges: [],
});

/** What each component shows on its picture in the "Add a section" dialog. */
export const SAMPLES = {
  banner: {
    heading: "Nová kolekce je tady",
    text: ["Měkké mikiny a trička z organické bavlny."],
    image: photo("hoodie-clay"),
    button: link("Prohlédnout kolekci"),
    tone: "light",
    side: "left",
  },
  columns: {
    heading: "Proč nakupovat u nás",
    per_row: "3",
    columns: [
      { image: photo("tee-sand"), heading: "Poctivé materiály", text: ["Vybíráme látky, které vydrží."] },
      { image: photo("tee-forest"), heading: "Šijeme v malém", text: ["Každý kus projde našima rukama."] },
      { image: photo("hoodie-ash"), heading: "Poradíme s velikostí", text: ["Napište nám, odpovíme."] },
    ],
  },
  comparison: {
    heading: "Které tričko vybrat",
    columns: [
      { name: "Basic", image: photo("tee-sand") },
      { name: "Henley", image: photo("tee-forest") },
      { name: "Oversize", image: photo("tee-ink") },
    ],
    rows: [
      { label: "Střih", first: "Rovný", second: "Přiléhavý", third: "Volný" },
      { label: "Materiál", first: "Bavlna", second: "Bavlna a len", third: "Bavlna" },
      { label: "Vhodné do sušičky", first: "+", second: "-", third: "+" },
    ],
  },
  gallery: {
    heading: "Z naší dílny",
    large_first: true,
    pictures: ["hoodie-clay", "tee-sand", "cap-olive", "tee-forest", "bag-natural"].map((name) => ({
      image: photo(name),
    })),
  },
  "logo-strip": { heading: "Napsali o nás", plate: false, logos: [] },
  newsletter: {
    heading: "Novinky do e-mailu",
    text: ["Dáme vám vědět o nových kolekcích."],
    tone: "light",
  },
  numbers: {
    heading: "Dílna v číslech",
    numbers: [
      { value: "2014", label: "rok založení" },
      { value: "12", label: "lidí v dílně" },
      { value: "100 %", label: "organická bavlna" },
    ],
  },
  "opening-hours": {
    heading: "Prodejna Brno",
    address: ["Ulice 12", "602 00 Brno"],
    days: [
      { day: "Pondělí až pátek", hours: "9:00 – 18:00" },
      { day: "Sobota", hours: "9:00 – 13:00" },
      { day: "Neděle", hours: "zavřeno" },
    ],
    note: [],
    phone: "+420 000 000 000",
    map: link("Ukázat na mapě"),
    image: photo("bag-natural"),
  },
  questions: {
    heading: "Časté otázky",
    questions: [
      { question: "Jak vybrat velikost?", answer: ["Změřte si oblíbené tričko a porovnejte ho s tabulkou."] },
      { question: "Mohu zboží vrátit?", answer: ["Ano."] },
      { question: "Kdy zásilku odešlete?", answer: ["Ano."] },
      { question: "Balíte i jako dárek?", answer: ["Ano."] },
    ],
  },
  quotes: {
    heading: "Co říkají zákazníci",
    quotes: [
      { text: ["Mikina sedí přesně a po roce praní vypadá pořád jako nová."], name: "Jana", detail: "Olomouc" },
      { text: ["Balíček dorazil druhý den a krásně zabalený."], name: "Petr", detail: "Plzeň" },
      { text: ["Poradili mi s velikostí a trefili se."], name: "Lucie", detail: "Praha" },
    ],
  },
  "shop-the-look": {
    heading: "Oblékněte se celí",
    text: [],
    image: photo("hoodie-ash"),
    products: [
      product("Mikina Ash", "hoodie-ash", "1 290 Kč"),
      product("Tričko Ink", "tee-ink", "490 Kč"),
      product("Kšiltovka Olive", "cap-olive", "390 Kč"),
      product("Taška Natural", "bag-natural", "290 Kč"),
    ],
  },
  steps: {
    heading: "Jak to funguje",
    steps: [
      { heading: "Vyberte si střih", text: ["Projděte nabídku a zvolte velikost."] },
      { heading: "Přidejte potisk", text: ["Nahrajte obrázek nebo napište text."] },
      { heading: "Ušijeme a pošleme", text: ["Hotový kus vám doručíme domů."] },
    ],
  },
  video: {
    title: "Jak vzniká naše mikina",
    text: ["Podívejte se do dílny."],
    image: photo("hoodie-clay"),
    video: "https://www.youtube.com/watch?v=x",
  },
};
