import type { SizeGuide as Guide, ShopModel } from "@platform/storefront-sdk/types";
import { experimental_AstroContainer as AstroContainer } from "astro/container";
import { expect, test } from "vitest";
import SizeGuide from "../src/components/SizeGuide.astro";

const shop = { base_path: "", locale: "sk", messages: { "nav.close": "Zavrieť" } };
const guide: Guide = {
  title: "Velikosti <triček>",
  locale: "cs",
  href: "/pages/velikosti",
  blocks: [
    { type: "heading", level: 2, text: "Jak měřit" },
    { type: "rich_text", html: '<div class="table-scroll"><table></table></div>' },
  ],
};

test("holds the guide in a closed dialog named by its title, with a way out", async () => {
  const container = await AstroContainer.create();
  const html = await container.renderToString(SizeGuide, {
    props: { guide, shop: shop as unknown as ShopModel },
  });
  const dialog = html.match(/<dialog\b[^>]*>/)?.[0] ?? "";
  expect(dialog).toContain('id="size-guide"');
  expect(dialog).not.toMatch(/\sopen/);
  const name = dialog.match(/aria-labelledby="([^"]+)"/)?.[1];
  expect(html).toMatch(new RegExp(`id="${name}"[^>]*>Velikosti &lt;triček&gt;<`));
  expect(dialog).toContain('lang="cs"');
  const form = html.match(/<form\b[^>]*method="dialog"[^>]*>/)?.[0];
  expect(form, "the button to close speaks the language of the shopper").toContain('lang="sk"');
  expect(html).toContain("Zavrieť");
  expect(html).toContain("Jak měřit");
  expect(html).toContain('<div class="table-scroll"><table></table></div>');
});
