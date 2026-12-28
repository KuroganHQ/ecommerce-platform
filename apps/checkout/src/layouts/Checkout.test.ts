import solid from "@astrojs/solid-js/server.js";
import { experimental_AstroContainer as AstroContainer } from "astro/container";
import { expect, test } from "vitest";
import Checkout from "./Checkout.astro";

const logo = {
  src: "/media/t/logo-640.png",
  srcset: "/media/t/logo-320.avif 320w",
  srcset_webp: "",
  srcset_fallback: "",
  width: 800,
  height: 200,
  alt: "Kočka",
};

async function header(props: object) {
  const container = await AstroContainer.create();
  container.addServerRenderer({ name: "@astrojs/solid-js", renderer: solid });
  const html = await container.renderToString(Checkout, {
    props: { title: "Pokladna", shopName: "Kočka", shopUrl: "http://demo.localhost", ...props },
  });
  return html.match(/<header.*<\/header>/s)?.[0] ?? "";
}

test("the header shows the logo and keeps the shop's name for screen readers", async () => {
  const html = await header({ logo });
  const img = html.match(/<img [^>]*logo-640\.png[^>]*>/)?.[0];
  expect(img).toContain('alt="Kočka"');
  expect(img).toContain('width="800"');
  expect(img).toContain('height="200"');
  expect(html).not.toContain(">Kočka</a>");
});

test.each([{ logo: null }, {}])("without a logo the header shows the name: %o", async (props) => {
  const html = await header(props);
  expect(html).toContain(">Kočka</a>");
  expect(html).not.toContain("<img");
});
