import * as i18n from "@solid-primitives/i18n";
import { describe, expect, it } from "vitest";
import { cs } from "../i18n/cs.ts";
import { en } from "../i18n/en.ts";
import { flatTexts } from "../i18n/flat.ts";
import { sk } from "../i18n/sk.ts";
import type { Schemas } from "./api.ts";
import { detectionParams, measureText, reportLink, sentenceKey } from "./insights.ts";

const dictionaries = { cs, sk, en };
type Locale = keyof typeof dictionaries;

const translator = (locale: Locale) =>
  i18n.translator(() => flatTexts(dictionaries[locale]), i18n.resolveTemplate);

function sentence(d: Schemas["Detection"], locale: Locale): string {
  return translator(locale)(sentenceKey(d), detectionParams(d, locale)).replaceAll("\u00a0", " ");
}

function measure(d: Schemas["Detection"], m: Schemas["InsightMeasure"], locale: Locale): string {
  return measureText(d, m, locale, translator(locale)).replaceAll("\u00a0", " ");
}

const funnel: Schemas["Detection"] = {
  kind: "funnel_drop",
  transition: "view_item_to_add_to_cart",
  recent: { from: 1000, to: 59 },
  baseline: { from: 3000, to: 243 },
};
const product: Schemas["Detection"] = {
  kind: "low_add_to_cart",
  product_id: "0190a0b0-0000-7000-8000-000000000001",
  views: 1250,
  adds: 15,
  shop_views: 20000,
  shop_adds: 1280,
};
const lcp: Schemas["Detection"] = {
  kind: "slow_page",
  template: "product",
  metric: "LCP",
  p75: 3412,
  samples: 412,
  requests: 9000,
};
const search: Schemas["Detection"] = {
  kind: "zero_result_search",
  query: "pink dress",
  searches: 1234,
};

describe("insight sentences", () => {
  it("states a funnel drop with both rates and the counts behind them", () => {
    expect(sentence(funnel, "en")).toBe(
      "Fell to 5.9% in the last 7 days, from 8.1% in the 21 days before (59 of 1,000 against 243 of 3,000).",
    );
    expect(sentence(funnel, "cs")).toBe(
      "Pokles na 5,9 % za posledních 7 dní z 8,1 % za 21 dní předtím (59 z 1 000 oproti 243 z 3 000).",
    );
  });

  it("compares a weak product's add-to-cart rate with the shop's", () => {
    expect(sentence(product, "en")).toBe(
      "Added to cart on 1.2% of views in the last 14 days, against 6.4% across the shop (15 of 1,250 views).",
    );
    expect(sentence(product, "sk")).toBe(
      "Do košíka sa pridáva pri 1,2 % zobrazení za posledných 14 dní, v celom obchode pri 6,4 % (15 z 1 250 zobrazení).",
    );
  });

  it("says in plain words what is slow, each speed against its own limit", () => {
    expect(sentence(lcp, "en")).toBe(
      "A quarter of visitors waits longer than 3.4 s for the main content. Good is up to 2.5 s (412 measurements in the last 14 days).",
    );
    expect(sentence({ ...lcp, metric: "INP", p75: 340.4 }, "cs")).toBe(
      "U čtvrtiny návštěvníků stránka reaguje na klepnutí déle než 340 ms. Dobře je do 200 ms (412 měření za posledních 14 dní).",
    );
    expect(sentence({ ...lcp, metric: "CLS", p75: 0.234 }, "en")).toBe(
      "For a quarter of visitors the content jumps by more than 0.23 while the page loads. Good is up to 0.1 (412 measurements in the last 14 days).",
    );
  });

  it("counts a search term's searches without results across all languages", () => {
    expect(sentence(search, "en")).toBe(
      "1,234 searches in the last 14 days found no products (all languages together).",
    );
    expect(sentence(search, "cs")).toBe(
      "1 234 hledání za posledních 14 dní nenašlo žádný produkt (všechny jazyky dohromady).",
    );
    expect(sentence(search, "sk")).toBe(
      "1 234 vyhľadávaní za posledných 14 dní nenašlo žiadny produkt (všetky jazyky spolu).",
    );
  });
});

describe("before/after measures", () => {
  it("states a funnel step's rate over the sessions that reached the step", () => {
    const m = { value: 0.059, samples: 1000 };
    expect(measure(funnel, m, "en")).toBe("5.9% of 1,000 visits");
    expect(measure(funnel, m, "cs")).toBe("5,9 % z 1 000 návštěv");
    expect(measure(funnel, m, "sk")).toBe("5,9 % z 1 000 návštev");
  });

  it("states a product's add-to-cart rate over its views", () => {
    const m = { value: 0.012, samples: 1250 };
    expect(measure(product, m, "en")).toBe("1.2% of 1,250 views");
    expect(measure(product, m, "cs")).toBe("1,2 % z 1 250 zobrazení");
    expect(measure(product, m, "sk")).toBe("1,2 % z 1 250 zobrazení");
  });

  it("states a page's p75 in the vital's unit over its measurements", () => {
    expect(measure(lcp, { value: 3412, samples: 412 }, "en")).toBe(
      "A quarter over 3.4 s (412 measurements)",
    );
    expect(measure({ ...lcp, metric: "INP" }, { value: 340.4, samples: 412 }, "cs")).toBe(
      "Čtvrtina nad 340 ms (412 měření)",
    );
    expect(measure({ ...lcp, metric: "CLS" }, { value: 0.234, samples: 412 }, "sk")).toBe(
      "Štvrtina nad 0,23 (412 meraní)",
    );
  });

  it("states a search term's searches without results as a count, zero included", () => {
    expect(measure(search, { value: 1234, samples: 1234 }, "en")).toBe(
      "Searches without results: 1,234",
    );
    expect(measure(search, { value: 0, samples: 0 }, "cs")).toBe("Hledání bez výsledků: 0");
    expect(measure(search, { value: 12, samples: 12 }, "sk")).toBe(
      "Vyhľadávania bez výsledkov: 12",
    );
  });

  it("says there is no data instead of a zero when the window has none", () => {
    const m = { value: null, samples: 0 };
    expect(measure(funnel, m, "en")).toBe("No data");
    expect(measure(product, m, "cs")).toBe("Žádná data");
    expect(measure(lcp, m, "sk")).toBe("Žiadne údaje");
  });
});

describe("the part of Reports an insight comes from", () => {
  it("opens exactly the days the insight counted", () => {
    const seen = (detection: Schemas["Detection"]) =>
      reportLink({ detection, last_detected_on: "2026-03-03" });
    expect(seen(funnel)).toEqual({
      part: "funnelTitle",
      href: "/analytics?from=2026-02-25&to=2026-03-03#funnel",
    });
    expect(seen(lcp)).toEqual({
      part: "webVitals",
      href: "/analytics?from=2026-02-18&to=2026-03-03#web-vitals",
    });
    expect(seen(search)).toEqual({
      part: "zeroSearches",
      href: "/analytics?from=2026-02-18&to=2026-03-03#zero-searches",
    });
  });

  it("is none for a product, which Reports cannot show alone", () => {
    expect(reportLink({ detection: product, last_detected_on: "2026-03-03" })).toBeUndefined();
  });
});
