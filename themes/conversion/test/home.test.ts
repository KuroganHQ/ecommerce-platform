import solid from "@astrojs/solid-js/server.js";
import { experimental_AstroContainer as AstroContainer } from "astro/container";
import { expect, test, vi } from "vitest";
import Home from "../src/pages/index.astro";

const pages = vi.hoisted((): Record<string, unknown> => ({}));
vi.mock("virtual:theme-tokens.css", () => ({}));
vi.mock("cloudflare:workers", () => ({
  env: {
    STOREFRONT: { fetch: async (url: string) => Response.json(pages[new URL(url).pathname]) },
  },
}));

pages["/shop"] = {
  name: "Kočka",
  base_path: "",
  locale: "cs",
  account_url: "http://ucet.localhost",
  menus: { main: [], footer: [] },
  markets: [],
  locales: [],
  legal_pages: [],
  messages: { "home.categories": "Kategorie", "home.for_you": "Pro vás" },
  consent: { purposes: [], policy_url: "/pages/cookies", text_version: "1" },
  tracking: { rum_sample_rate: 0 },
  trust: { delivery: "", returns: "", payments: [], payment_methods: [], carriers: [] },
};

const image = (name: string) => ({
  alt: name,
  width: 800,
  height: 600,
  src: `/media/${name}.jpeg`,
  srcset: `/media/${name}.avif 640w`,
  srcset_webp: "",
  srcset_fallback: "",
});
const hero = (picture: object | null) => ({
  id: "hero",
  type: "hero",
  title: "Léto",
  subtitle: "Lehké bundy",
  image: picture,
  cta: { label: "Prohlédnout", href: "/c/trika" },
});
const tile = { label: "Trika", href: "/c/trika", image: image("trika") };
const story = {
  id: "story",
  type: "text_picture",
  title: "Náš příběh",
  paragraphs: ["Šijeme <b>doma</b>.", "Od roku 1990."],
  image: image("dilna"),
  image_side: "left",
  button: { label: "O nás", href: "/pages/o-nas" },
};

async function render(sections?: object[], old: object = {}) {
  pages["/pages/home"] = {
    ...old,
    sections,
    seo: {
      title: "Kočka",
      description: "",
      canonical: "http://k.localhost/",
      alternates: [],
      json_ld: [],
      robots: null,
    },
  };
  const container = await AstroContainer.create();
  container.addServerRenderer({ renderer: solid });
  container.addClientRenderer({
    name: solid.name,
    entrypoint: "@astrojs/solid-js/client.js",
  });
  const html = await container.renderToString(Home, {
    request: new Request("http://k.localhost/"),
  });
  return html.slice(html.indexOf("<main"), html.indexOf("</main>"));
}

test("the page shows the shop's sections in the shop's order and skips a type it has no file for", async () => {
  const main = await render([
    hero(image("leto")),
    story,
    { id: "video", type: "video", title: "Neznámé" },
    {
      id: "tiles",
      type: "categories",
      layout: "small",
      title: "Oddělení",
      tiles: [tile],
      product_count: null,
    },
    { id: "for-you", type: "for_you" },
    {
      id: "news",
      type: "blog",
      title: "Čtení",
      more: { label: "Vše", href: "/blog" },
      posts: [
        {
          title: "Mikiny",
          href: "/blog/mikiny",
          excerpt: "",
          published_at: "2026-12-01T00:00:00Z",
          image: null,
        },
      ],
    },
  ]);
  const at = ["Léto", "Náš příběh", "Oddělení", "Pro vás", "Čtení"].map((t) => main.indexOf(t));
  expect(at).not.toContain(-1);
  expect(at).toEqual([...at].sort((a, b) => a - b));
  expect(main).not.toContain("Neznámé");
  expect(main.match(/<h1/g)).toHaveLength(1);
  expect(main).toContain("Šijeme &lt;b&gt;doma&lt;/b&gt;.");
  expect(main.match(/<img[^>]*loading="eager"/g)).toHaveLength(1);
});

test("without a hero picture the first large one below it loads at once", async () => {
  const large = {
    id: "large",
    type: "categories",
    layout: "large",
    title: null,
    tiles: [tile],
    product_count: 2,
  };
  const main = await render([hero(null), large, story]);
  const eager = main.match(/<img[^>]*loading="eager"[^>]*>/g);
  expect(eager).toHaveLength(1);
  expect(eager?.[0]).toContain("trika.jpeg");
  expect(main).toContain('aria-label="Kategorie"');
});

test("a products section keeps its id as the address that menus and shared links use", async () => {
  const row = {
    id: "featured",
    type: "products",
    layout: "row",
    title: "Nejprodávanější",
    products: [],
    more: null,
  };
  const main = await render([hero(null), row]);
  expect(main).toContain('<section id="featured"');
  expect(main).toContain('href="#featured"');
});

test("an API that sends no sections yet still gets a page with the hero", async () => {
  const main = await render(undefined, { hero: hero(image("leto")), categories: [tile] });
  expect(main.match(/<h1/g)).toHaveLength(1);
  expect(main).toContain("Léto");
  expect(main).toContain("leto.jpeg");
  expect(main).not.toContain("Trika");
});
