import { readFileSync } from "node:fs";
import solid from "@astrojs/solid-js/server.js";
import { experimental_AstroContainer as AstroContainer } from "astro/container";
import type { AstroComponentFactory } from "astro/runtime/server/index.js";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";
import { truck } from "../src/lib/icons";
import presets from "../src/theme/presets.json";

const pages = vi.hoisted((): Record<string, unknown> => ({}));
vi.mock("virtual:theme-tokens.css", () => ({}));
vi.mock("cloudflare:workers", () => ({
  env: {
    STOREFRONT: { fetch: async (url: string) => Response.json(pages[new URL(url).pathname]) },
  },
}));

const money = (formatted: string) => ({ amount: 1, currency: "CZK", formatted });
const image = (name: string) => ({
  alt: name,
  width: 800,
  height: 1000,
  src: `/media/${name}.jpeg`,
  srcset: `/media/${name}.avif 640w`,
  srcset_webp: "",
  srcset_fallback: "",
});
const card = (name: string, more: object = {}) => ({
  id: name,
  slug: name.toLowerCase(),
  name,
  images: [image(name)],
  price: money("499 Kč"),
  price_varies: false,
  stock: "in_stock",
  badges: [],
  swatches: [],
  ...more,
});
const cards = [
  card("Mikina", {
    price: money("1 192 Kč"),
    reference_price: money("1 341 Kč"),
    discount_percent: 11,
    unit_price: { price: money("2 980 Kč"), unit: "kg" },
  }),
  card("Čepice", { stock: "out_of_stock", images: [] }),
];
const seo = {
  title: "Kočka",
  description: "",
  canonical: "http://k.localhost/",
  alternates: [],
  json_ld: [],
  robots: null,
};
const variant = {
  id: "v1",
  sku: "KC-1",
  options: {},
  price: money("1 192 Kč"),
  reference_price: money("1 341 Kč"),
  discount_percent: 11,
  stock: "in_stock",
  is_default: true,
  image_index: null,
};

pages["/shop"] = {
  name: "Kočka",
  base_path: "",
  locale: "cs",
  account_url: "http://ucet.localhost",
  menus: { main: [{ label: "Trika", href: "/c/trika", children: [] }], footer: [] },
  markets: [],
  locales: [],
  legal_pages: [],
  messages: {
    "price.lowest_30_days_short": "Nejnižší cena za 30 dní: {price}",
    "price.unit": "{price} / {unit}",
    "price.lowest_30_days": "Nejnižší cena za 30 dní před slevou: {price}",
    "product.out_of_stock": "Vyprodáno",
    "product.delivery": "Doručení {from}–{to}",
    "checkout.delivery_on": "Doručení: {from}",
    "listing.empty": "V této kategorii zatím nic není.",
    "cart.add": "Přidat do košíku",
    "trust.free_shipping_from": "Doprava zdarma od {amount}",
  },
  free_shipping_threshold: money("1 500 Kč"),
  consent: { purposes: [], policy_url: "/pages/cookies", text_version: "1" },
  tracking: { rum_sample_rate: 0 },
  trust: {
    delivery: "Do sedmi dnů",
    returns: "Vrácení 30 dní",
    payments: [],
    payment_methods: [],
    carriers: [],
  },
};
pages["/pages/home"] = {
  seo,
  sections: [
    {
      id: "hero",
      type: "hero",
      title: "Léto",
      subtitle: "Lehké bundy",
      image: image("leto"),
      cta: { label: "Prohlédnout", href: "/c/trika" },
    },
    {
      id: "large",
      type: "categories",
      layout: "large",
      title: "Oddělení",
      tiles: [
        { label: "Trika", href: "/c/trika", image: image("trika") },
        { label: "Bez fotky", href: "/c/nic", image: null },
      ],
      product_count: 2,
    },
    {
      id: "small",
      type: "categories",
      layout: "small",
      title: "Podle druhu",
      tiles: [{ label: "Svetry", href: "/c/svetry", image: image("svetry") }],
      product_count: null,
    },
    { id: "row", type: "products", layout: "row", title: "Oblíbené", products: cards, more: null },
    {
      id: "grid",
      type: "products",
      layout: "grid",
      title: "Nejlepší",
      products: cards,
      more: { label: "Všechno z nejlepších", href: "/c/vse" },
    },
  ],
};
const listing = {
  seo,
  title: "Trika",
  breadcrumbs: [{ label: "Domů", href: "/" }],
  category: { description_html: "<p>Popis trik</p>" },
  subcategories: [{ label: "S potiskem", href: "/c/potisk" }],
  facets: [
    {
      key: "barva",
      label: "Barva",
      values: [
        { value: "modra", label: "Modrá", selected: true, disabled: false, href: "/c/trika" },
      ],
    },
  ],
  sort: [{ value: "best", label: "Doporučené", selected: true }],
  total: 2,
  products: cards,
  pagination: { page: 1, pages: 2, prev: null, next: "/c/trika?page=2" },
};
pages["/pages/category/trika"] = listing;
pages["/pages/category/prazdna"] = {
  ...listing,
  title: "Prázdná",
  facets: [],
  products: [],
  total: 0,
  pagination: { page: 1, pages: 1, prev: null, next: null },
};
const product = (name: string, variants: object[]) => ({
  seo,
  breadcrumbs: [{ label: "Domů", href: "/" }],
  delivery_estimate: null,
  reviews: { summary: null, items: [], verification_url: null, ai_summary: null },
  product: {
    id: name,
    slug: name,
    name,
    brand: null,
    short_description: null,
    description_html: "<p>Popis</p>",
    images: [image(name)],
    options: [],
    variants,
    parameters: [],
    gpsr: null,
  },
});
pages["/pages/product/vyprodana"] = product("Vyprodaná", [{ ...variant, stock: "out_of_stock" }]);
pages["/pages/product/ceka"] = product("Čeká", [{ ...variant, stock: "backorder" }]);
pages["/recommendations"] = { products: [], strategy: "none" };
pages["/pages/product/mikina"] = {
  seo,
  breadcrumbs: [{ label: "Domů", href: "/" }],
  delivery_estimate: { from: "2026-01-12", to: "2026-01-14" },
  reviews: {
    summary: { average: 4.8, count: 12, histogram: [0, 0, 0, 2, 10] },
    items: [],
    verification_url: null,
    ai_summary: null,
  },
  product: {
    id: "p1",
    slug: "mikina",
    name: "Mikina",
    brand: "Horal",
    short_description: "Hřeje.",
    description_html: "<p>Popis mikiny</p>",
    images: [image("mikina"), image("zada")],
    options: [],
    variants: [variant],
    parameters: [{ name: "Materiál", value: "Vlna" }],
    gpsr: null,
  },
};

const styles = readFileSync(new URL("../src/styles/global.css", import.meta.url), "utf8");

const luminance = (hex: string) => {
  const [r = 0, g = 0, b = 0] = [1, 3, 5].map((i) => {
    const v = Number.parseInt(hex.slice(i, i + 2), 16) / 255;
    return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
};
const contrast = (a: string, b: string) => {
  const [dark = 0, light = 0] = [luminance(a), luminance(b)].sort((x, y) => x - y);
  return (light + 0.05) / (dark + 0.05);
};

const order = (html: string, texts: string[]) => {
  const at = texts.map((text) => html.indexOf(text));
  expect(at, texts.join(" · ")).not.toContain(-1);
  expect(at).toEqual([...at].sort((a, b) => a - b));
};

test("no two presets lay the shop out the same", () => {
  const layouts = presets.map((p) => Object.values(p.variants).join(" "));
  expect(new Set(layouts).size).toBe(layouts.length);
});

test.each(["focus-on-photo", "card-photos"])(
  "the ring of %s stands out from every photo",
  (utility) => {
    const [rule = ""] = styles.slice(styles.indexOf(`@utility ${utility} {`)).split("\n}\n");
    const full = (hex: string) => (hex.length === 4 ? hex.replace(/[\da-f]/g, "$&$&") : hex);
    const [a = "", b = ""] = (rule.match(/#[\da-f]{3,6}\b/g) ?? []).map(full);
    for (let grey = 0; grey <= 255; grey++) {
      const photo = `#${grey.toString(16).padStart(2, "0").repeat(3)}`;
      expect(Math.max(contrast(a, photo), contrast(b, photo)), photo).toBeGreaterThanOrEqual(3);
    }
  },
);

describe.each(presets)("preset $key", (preset) => {
  beforeEach(() => {
    vi.resetModules();
    vi.doMock("../src/theme/active.json", () => ({ default: { ...preset, overrides: {} } }));
  });

  async function whole(page: { default: AstroComponentFactory }, slug?: string) {
    const container = await AstroContainer.create();
    container.addServerRenderer({ renderer: solid });
    container.addClientRenderer({ name: solid.name, entrypoint: "@astrojs/solid-js/client.js" });
    const html = await container.renderToString(page.default, {
      request: new Request("http://k.localhost/"),
      params: { slug },
      partial: false,
    });
    expect(html.match(/<h1/g)).toHaveLength(1);
    return html;
  }

  async function main(page: { default: AstroComponentFactory }, slug?: string) {
    const html = await whole(page, slug);
    return html.slice(html.indexOf("<main"), html.indexOf("</main>"));
  }

  test("home shows every section of the shop in its order and loads one picture at once", async () => {
    const html = await main(await import("../src/pages/index.astro"));
    const headings = ["Oddělení", "Podle druhu", "Oblíbené", "Nejlepší"];
    order(html, ["Léto</h1>", ...headings.map((text) => `${text}</h2>`)]);
    for (const text of [
      "Lehké bundy",
      "Prohlédnout",
      "Bez fotky",
      "Svetry",
      "Všechno z nejlepších",
    ])
      expect(html).toContain(text);
    expect(html.match(/<img[^>]*fetchpriority="high"/g)).toHaveLength(1);
    expect(html).toContain('<section id="row"');
  });

  test("small cards of the home page swipe through their photos in Drevo, not in Štart", async () => {
    const home = pages["/pages/home"] as { sections: { id: string }[] };
    const photos = [image("a"), image("b")];
    const grid = {
      ...home.sections.find((s) => s.id === "grid"),
      products: ["Stůl", "Lampa", "Police"].map((name) => card(name, { images: photos })),
    };
    pages["/pages/home"] = { ...home, sections: [home.sections[0], grid] };
    const html = await main(await import("../src/pages/index.astro"));
    pages["/pages/home"] = home;
    const small = html.slice(html.indexOf("Lampa"));
    if (preset.key === "drevo") expect(small).toContain("card-rail");
    if (preset.key === "start") expect(small).not.toContain("card-rail");
  });

  test("the focus ring on a coloured first section stands out from it", async () => {
    const html = await main(await import("../src/pages/index.astro"));
    const [, ground, ring] =
      html.match(/bg-\[(var\(--hero-ground.*?)\] .*?\[--focus-ring:(.*?)\]/) ?? [];
    expect(Boolean(ground && ring)).toBe(preset.variants.home === "shelves");
    if (!ground || !ring) return;
    const values: Record<string, string> = { ...preset.style };
    for (const [name, color] of Object.entries(preset.tokens.colors))
      values[`color-${name}`] = color;
    const color = (value: string): string => {
      const [, name = "", fallback = ""] = value.match(/^var\(--([\w-]+),?(.*)\)$/) ?? [];
      return name ? color(values[name] ?? fallback) : value;
    };
    expect(contrast(color(ground), color(ring))).toBeGreaterThanOrEqual(3);
  });

  test("goods sold by weight show the price of a kilogram on the card", async () => {
    const html = await main(await import("../src/pages/c/[...slug].astro"), "trika");
    expect(html).toContain("2 980 Kč / kg");
  });

  test("a reduced card shows the lowest price of 30 days, a sold out one says so", async () => {
    const html = await main(await import("../src/pages/c/[...slug].astro"), "trika");
    expect(html).toContain("Nejnižší cena za 30 dní: 1 341 Kč");
    expect(html.match(/−11 %/g)).toHaveLength(1);
    expect(html).toContain("Vyprodáno");
    order(html, ["Trika", "Popis trik", "Mikina", "Čepice"]);
    for (const text of ["S potiskem", "Barva", "Modrá", "Doporučené", "/c/trika?page=2"])
      expect(html).toContain(text);
  });

  test("an empty category says so and leads on", async () => {
    const html = await main(await import("../src/pages/c/[...slug].astro"), "prazdna");
    order(html, ["Prázdná", "V této kategorii zatím nic není.", 'href="/c/trika"']);
    expect(html).not.toContain('name="sort"');
  });

  test("the product page has the price, its 30-day low, the button and the delivery", async () => {
    const html = await main(await import("../src/pages/p/[slug].astro"), "mikina");
    for (const text of [
      "Mikina</h1>",
      "Horal",
      "Hřeje.",
      "4,8",
      "1 192 Kč",
      "Nejnižší cena za 30 dní před slevou: 1 341 Kč",
      "Přidat do košíku",
      "Doručení po 12. 1.–st 14. 1.",
      "Doprava zdarma od 1 500 Kč",
      "Materiál",
      "Popis mikiny",
    ])
      expect(html).toContain(text);
    expect(html.match(/<img[^>]*fetchpriority="high"/g)).toHaveLength(1);
  });

  test("a delivery on one day names the day once", async () => {
    const slug = "/pages/product/mikina";
    const range = pages[slug] as object;
    pages[slug] = { ...range, delivery_estimate: { from: "2026-01-12", to: "2026-01-12" } };
    const html = await main(await import("../src/pages/p/[slug].astro"), "mikina");
    pages[slug] = range;
    expect(html).toContain("Doručení: po 12. 1.");
  });

  describe("a shop with paid delivery", () => {
    const shop = pages["/shop"] as { trust: object };
    const sells = (delivery: string) => {
      pages["/shop"] = {
        ...shop,
        free_shipping_threshold: null,
        trust: { ...shop.trust, delivery },
      };
    };
    afterEach(() => {
      pages["/shop"] = shop;
    });

    test("only goods in stock promise a delivery, the others returns", async () => {
      sells("Do sedmi dnů");
      const product = await import("../src/pages/p/[slug].astro");
      expect(await whole(product, "mikina")).toContain("Do sedmi dnů");
      for (const slug of ["vyprodana", "ceka"]) {
        const html = await whole(product, slug);
        expect(html).not.toMatch(/Do sedmi dnů|Doručení/);
        expect(html).toContain("Vrácení 30 dní");
      }
    });

    test("without a set time no page leaves an empty promise", async () => {
      sells("");
      const [home, product] = [
        await whole(await import("../src/pages/index.astro")),
        await main(await import("../src/pages/p/[slug].astro"), "ceka"),
      ];
      expect(home).toContain("Vrácení 30 dní");
      expect(home).not.toMatch(/<p class="bg-panel[^>]*><\/p>/);
      expect(product).not.toContain(truck);
    });
  });
});
