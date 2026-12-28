import type { SizeGuide as Guide, ShopModel } from "@platform/storefront-sdk/types";
import { experimental_AstroContainer as AstroContainer } from "astro/container";
import { expect, test } from "vitest";
import SizeGuide from "../src/components/SizeGuide.astro";

const shop = { base_path: "", locale: "cs", messages: { "nav.close": "Zavřít" } };
const guide: Guide = {
  title: "Velikosti <triček>",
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
  expect(html).toMatch(/<form\b[^>]*method="dialog"/);
  expect(html).toContain("Zavřít");
  expect(html).toContain("Jak měřit");
  expect(html).toContain('<div class="table-scroll"><table></table></div>');
});
