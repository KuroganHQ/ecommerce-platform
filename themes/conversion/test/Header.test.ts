import solid from "@astrojs/solid-js/server.js";
import type { ShopModel } from "@platform/storefront-sdk/types";
import { experimental_AstroContainer as AstroContainer } from "astro/container";
import { expect, test } from "vitest";
import Header from "../src/components/Header.astro";

const shop = {
  name: "Kočka",
  base_path: "",
  locale: "cs",
  account_url: "http://ucet.localhost",
  menus: { main: [], footer: [] },
  messages: {},
  trust: { delivery: "", returns: "", payments: [], payment_methods: [], carriers: [] },
} as unknown as ShopModel;

const logo = {
  src: "/media/t/logo-640.png",
  srcset: "/media/t/logo-320.avif 320w, /media/t/logo-800.avif 800w",
  srcset_webp: "",
  srcset_fallback: "",
  width: 800,
  height: 200,
  alt: "Kočka",
};

async function render(model: object) {
  const container = await AstroContainer.create();
  container.addServerRenderer({ name: "@astrojs/solid-js", renderer: solid });
  const html = await container.renderToString(Header, {
    props: { shop: { ...shop, ...model } as ShopModel },
  });
  const [bar = "", drawer = ""] = html.split('id="nav-drawer"');
  return { bar, drawer };
}

test("the bar shows the logo at its own ratio, the dark drawer keeps the name", async () => {
  const { bar, drawer } = await render({ logo });
  const img = bar.match(/<img [^>]*logo-640\.png[^>]*>/)?.[0];
  expect(img).toContain('alt="Kočka"');
  expect(img).toContain('width="800"');
  expect(img).toContain('height="200"');
  expect(img).toContain('loading="eager"');
  expect(bar).not.toContain(">Kočka</a>");
  expect(drawer).toContain(">Kočka</a>");
  expect(drawer).not.toContain("<img");
});

test.each([{ logo: null }, {}])("without a logo the bar shows the name: %o", async (model) => {
  const { bar } = await render(model);
  expect(bar).toContain(">Kočka</a>");
  expect(bar).not.toContain("<img");
});
