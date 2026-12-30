/** A size guide on the demo shop: written and given in the admin, read by a shopper. */
import { expect, type Page, test } from "@playwright/test";
import { tabTo } from "../keyboard";
import { testContext } from "../rate-client";
import { CZ, decideConsent, hydrated, SK } from "../storefront/support";
import {
  adminApi,
  emptyPage,
  eventually,
  expectAccessible,
  openPage,
  run,
  signInOwner,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const title = `Velikosti ${run}`;
const slug = `velikosti-${run}`;
const products = ["Mikina College", "Mikina Teplá"];
const addresses = ["/p/mikina-college", "/p/mikina-tepla"];
const inCategory = "/p/cepice-fisherman";
let page: Page;
let guide: string;

const link = (shopper: Page, name = "Průvodce velikostmi") =>
  shopper.getByRole("main").getByRole("link", { name, exact: true });
const dialog = (shopper: Page, name = title) => shopper.getByRole("dialog", { name });
const picker = () => page.getByRole("combobox", { name: "Size guide", exact: true });

async function openAt(shopper: Page, path: string) {
  await shopper.goto(path);
  await hydrated(shopper);
}

const linked = (shopper: Page, path: string, links: number) =>
  eventually(async () => {
    await shopper.goto(CZ + path);
    return (await link(shopper).count()) === links;
  });

async function table(cells: string[][]) {
  await page.getByRole("button", { name: "Add block", exact: true }).click();
  await page.getByRole("menuitem", { name: "Table", exact: true }).click();
  await expect(page.getByRole("button", { name: "Add block", exact: true })).toBeFocused();
  await page.getByLabel("Name of the table").fill("Rozměry v cm");
  const [header = [], ...rows] = cells;
  for (let i = 2; i < header.length; i++)
    await page.getByRole("button", { name: "Add column", exact: true }).click();
  for (let i = 1; i < rows.length; i++)
    await page.getByRole("button", { name: "Add row", exact: true }).click();
  for (const [i, text] of header.entries())
    await page.getByLabel(`Heading of column ${i + 1}`, { exact: true }).fill(text);
  for (const [r, row] of rows.entries())
    for (const [c, text] of row.entries())
      await page.getByLabel(`Row ${r + 1}, column ${c + 1}`, { exact: true }).fill(text);
}

const sizes = (name: string, chest: string) => [
  [name, chest, "Pas", "Boky", "Délka", "Rukáv"],
  ["S", "88–92", "76–80", "90–94", "68", "61"],
  ["M", "96–100", "84–88", "98–102", "70", "62"],
];

test.beforeAll(async ({ browser }) => {
  page = await signInOwner(browser);
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
});

test.afterAll(async () => {
  if (guide) await adminApi(page, "DELETE", `/pages/${guide}`);
  await page?.context().close();
});

test("staff write a guide with a table in two languages and see it on a phone", async () => {
  await emptyPage(page, title);
  guide = page.url().split("/").pop() ?? "";
  await table(sizes("Velikost", "Hrudník"));
  await expectAccessible(page, "table editor");
  const text = page.locator('[data-section="page-text"]');
  await text.getByRole("tab", { name: "Slovak" }).click();
  await text.getByRole("button", { name: "Write the title", exact: true }).click();
  await expect(page.getByLabel("Title", { exact: true })).toBeFocused();
  await page.getByLabel("Title", { exact: true }).fill(`Veľkosti ${run}`);
  await page.getByRole("button", { name: "Save title and address", exact: true }).click();
  await table(sizes("Veľkosť", "Hrudník SK"));
  await expect(page.getByTestId("save-state")).toHaveText(
    "Draft saved. Shoppers do not see it yet.",
  );
  await text.getByRole("tab", { name: "Czech" }).click();
  const shop = page.locator('iframe[title="Preview"]').contentFrame();
  await expect(shop.getByRole("heading", { level: 1, name: title })).toBeVisible();
  await expect(shop.getByRole("table", { name: "Rozměry v cm" })).toBeVisible();
  await page.getByRole("button", { name: "Publish page", exact: true }).click();
  await expect(page.getByText("The page is published.", { exact: true })).toBeVisible();
});

test("the guide goes to two products at once and to a category", async () => {
  await page.goto("/products?q=Mikina");
  for (const name of products)
    await page.getByRole("checkbox", { name: `Select ${name}`, exact: true }).press("Space");
  const selected = page.getByRole("region", { name: "Selected products" });
  await selected.getByRole("button", { name: "Size guide", exact: true }).click();
  const choice = page.getByRole("dialog", { name: "Size guide" });
  await choice.getByRole("combobox", { name: "Size guide" }).selectOption({ label: title });
  await expectAccessible(page, "size guide for several products");
  await choice.getByRole("button", { name: "Save", exact: true }).click();
  await expect(selected).toHaveCount(0);
  await page.getByRole("link", { name: products[0], exact: true }).click();
  await expect(picker()).toHaveValue(guide);
  await expect(page.getByText("Shoppers find a link to it beside the choice")).toContainText(
    "Languages of the page: Czech and Slovak.",
  );

  await openPage(page, "Products", "Categories");
  await page.getByRole("button", { name: "Čepice a kšiltovky", exact: true }).click();
  const category = page.getByRole("dialog");
  await category.getByRole("combobox", { name: "Size guide" }).selectOption({ label: title });
  await expectAccessible(page, "size guide of a category");
  await category.getByRole("button", { name: "Save", exact: true }).click();
  await expect(category).toHaveCount(0);
  await page.goto("/products?q=Fisherman");
  await page.getByRole("link", { name: "Čepice Fisherman", exact: true }).click();
  await expect(picker()).toHaveValue("");
  await expect(
    page.getByText(`Shoppers see “${title}” from the category “Čepice a kšiltovky”.`),
  ).toBeVisible();
});

for (const [device, viewport] of Object.entries({
  phone: { width: 390, height: 844 },
  desktop: { width: 1440, height: 900 },
}))
  test(`a shopper reads it over the product by keyboard (${device})`, async ({ browser }) => {
    const context = await testContext(browser, { viewport, locale: "cs-CZ" });
    await decideConsent(context);
    const shopper = await context.newPage();
    for (const path of [...addresses, inCategory]) await linked(shopper, path, 1);
    await openAt(shopper, CZ + (addresses[0] ?? ""));
    await tabTo(shopper, link(shopper));
    await shopper.keyboard.press("Enter");
    await expect(dialog(shopper)).toBeVisible();
    await expect(dialog(shopper).getByRole("button", { name: "Zavřít" })).toBeFocused();
    const sizesTable = dialog(shopper).getByRole("table", { name: "Rozměry v cm" });
    await expect(sizesTable.getByRole("rowheader", { name: "M", exact: true })).toBeVisible();
    await expect(sizesTable.getByRole("columnheader", { name: "Hrudník" })).toBeVisible();
    await expectAccessible(shopper, `size guide on a ${device}`);

    const box = dialog(shopper).getByRole("region", { name: "Rozměry v cm" });
    await tabTo(shopper, box);
    const lines = await sizesTable
      .getByRole("row", { name: /^M / })
      .evaluate((row) => row.clientHeight / Number.parseFloat(getComputedStyle(row).lineHeight));
    expect(lines, "a range stays on one line").toBeLessThan(2.5);
    const wide = await box.evaluate((el) => el.scrollWidth > el.clientWidth);
    expect(wide).toBe(device === "phone");
    if (wide) {
      await shopper.keyboard.press("ArrowRight");
      await expect.poll(() => box.evaluate((el) => el.scrollLeft)).toBeGreaterThan(0);
    }
    expect(
      await shopper.evaluate(() =>
        [
          document.scrollingElement,
          ...Array.from(document.querySelectorAll("dialog[open], dialog[open] > *")),
        ]
          .filter((el) => el && el.scrollWidth > el.clientWidth)
          .map((el) => el?.tagName),
      ),
      "nothing but the table scrolls sideways",
    ).toEqual([]);
    await shopper.keyboard.press("Escape");
    await expect(dialog(shopper)).toBeHidden();
    await expect(link(shopper)).toBeFocused();
    await expect(shopper).toHaveURL(CZ + (addresses[0] ?? ""));

    await decideConsent(context, SK);
    await openAt(shopper, SK + (addresses[1] ?? ""));
    await link(shopper, "Sprievodca veľkosťami").click();
    await expect(
      dialog(shopper, `Veľkosti ${run}`).getByRole("columnheader", { name: "Hrudník SK" }),
    ).toBeVisible();
    await context.close();
  });

test("without JavaScript the link opens the guide as a page", async ({ browser }) => {
  const context = await testContext(browser, { javaScriptEnabled: false, locale: "cs-CZ" });
  const shopper = await context.newPage();
  await shopper.goto(CZ + inCategory);
  await expect(dialog(shopper)).toHaveCount(0);
  await link(shopper).click();
  await expect(shopper).toHaveURL(`${CZ}/pages/${slug}`);
  await expect(shopper.getByRole("heading", { level: 1, name: title })).toBeVisible();
  await expect(shopper.getByRole("table", { name: "Rozměry v cm" })).toBeVisible();
  await context.close();
});

test("a hidden guide leaves no link", async ({ browser }) => {
  await page.goto(`/content/pages/${guide}`);
  await page.getByRole("button", { name: "Take out of the shop", exact: true }).click();
  const question = page.getByRole("dialog");
  await question.getByRole("button", { name: "Take out of the shop", exact: true }).click();
  await expect(page.getByText("The page is out of the shop.", { exact: true })).toBeVisible();
  const shopper = await (await testContext(browser)).newPage();
  for (const path of [...addresses, inCategory]) {
    await linked(shopper, path, 0);
    await expect(shopper.getByRole("button", { name: "Přidat do košíku" }).first()).toBeVisible();
    await expect(shopper.locator("#size-guide")).toHaveCount(0);
  }
  await shopper.context().close();
});
