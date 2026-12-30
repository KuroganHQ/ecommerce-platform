import { expect, test } from "@playwright/test";
import { expectAccessible } from "../admin/support.ts";

const SITE = `http://developers.localhost:${process.env.HTTP_PORT ?? "8080"}`;

test("a developer finds a chapter by search, and nothing leaves the site", async ({ page }) => {
  const elsewhere: string[] = [];
  page.on("request", (r) => {
    if (!r.url().startsWith(SITE) && !r.url().startsWith("data:")) elsewhere.push(r.url());
  });
  await page.goto(SITE);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Build for a shop");

  await page.getByRole("button", { name: "Search" }).click();
  await page.getByRole("dialog").getByRole("textbox").fill("constant time");
  await page.getByRole("dialog").getByRole("link", { name: "Check the signature" }).first().click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("Check the signature");
  expect(elsewhere).toEqual([]);
});

test("a page is also Markdown, with the same samples", async ({ page, request }) => {
  await page.goto(`${SITE}/webhooks/signature/`);
  const link = page.getByRole("link", { name: "This page as Markdown" });
  const copy = await request.get(`${SITE}${await link.getAttribute("href")}`);
  expect(copy.headers()["content-type"]).toContain("text/plain");
  expect(await copy.text()).toContain("hash_equals");
  expect(await (await request.get(`${SITE}/llms.txt`)).text()).toContain(`${SITE}/webhooks.md`);
});

for (const colorScheme of ["light", "dark"] as const)
  test(`the pages fit a phone and can be read by everybody, ${colorScheme}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await page.emulateMedia({ colorScheme });
    for (const path of ["/", "/api/errors/", "/webhooks/signature/", "/reference/products/"]) {
      await page.goto(`${SITE}${path}`);
      const beyond = await page.evaluate(() => document.documentElement.scrollWidth - innerWidth);
      expect(beyond, path).toBeLessThanOrEqual(0);
      // The code blocks become scrollable by keyboard a moment after the page has loaded.
      await expect(() => expectAccessible(page, path)).toPass({ timeout: 10_000 });
    }
  });
