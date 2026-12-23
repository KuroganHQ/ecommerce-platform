/** Online store pages (SHOP-166): what a shop owner sees and does on Pages, Menus and Synonyms. */
import { expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  expectAccessible,
  magicLink,
  openPage,
  run,
  signInOwner,
  sql,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const slug = `store-${run}`;
const owner = `store-owner-${run}@example.test`;
const TENANT = `(SELECT id FROM platform.tenants WHERE slug = '${slug}')`;
let page: Page;
let shop = "";

const saved = () => expect(page.getByText("Changes saved", { exact: true }).last()).toBeVisible();
const save = async () => {
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await saved();
};

async function api<T>(method: string, path: string, body?: unknown): Promise<T> {
  return page.evaluate(
    async ([verb, url, sent]) => {
      const token = await (await fetch("/api/auth/token", { credentials: "same-origin" })).json();
      const res = await fetch(`http://api.localhost:${location.port}${url}`, {
        method: verb as string,
        headers: {
          authorization: `Bearer ${(token as { token: string }).token}`,
          "x-tenant-id": localStorage.getItem("admin.tenant") ?? "",
          "content-type": "application/json",
        },
        body: sent === undefined ? undefined : JSON.stringify(sent),
      });
      if (!res.ok) throw new Error(`${verb} ${url}: ${res.status} ${await res.text()}`);
      return res.json();
    },
    [method, path, body] as const,
  ) as Promise<T>;
}

const headerLinks = async () => {
  const model = (await (await page.request.get(`${shop}/_p/public/shop`)).json()) as {
    menus: { main: { label: string }[] };
  };
  return model.menus.main.map((m) => m.label);
};

test.beforeAll(async ({ browser }) => {
  createTenant(slug, `Store ${run}`, owner);
  page = await (await testContext(browser)).newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
  shop = `http://${slug}.localhost:${new URL(page.url()).port}`;
  for (const [cs, path] of [
    ["Hrnky", "hrnky"],
    ["Talíře", "talire"],
  ])
    await api("POST", "/admin/v1/categories", {
      parent_id: null,
      translations: [{ locale: "cs", name: cs, slug: path }],
    });
});

test.afterAll(async () => {
  await page.context().close();
});

test("a page says its name and state, opens in the shop and can be scheduled", async () => {
  await openPage(page, "Online store", "Pages");
  await expect(page.getByText("No pages yet")).toBeVisible();
  await page.getByRole("link", { name: "New page" }).first().click();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText("Fill in the title in this language: Czech.");

  await page.getByLabel("Title", { exact: true }).fill("O nás");
  await save();
  await expect(page).toHaveURL(/\/content\/pages\/[0-9a-f-]{36}$/);
  await expect(page.getByRole("heading", { level: 1, name: "O nás" })).toBeVisible();
  await expect(page.getByRole("link", { name: "View in shop" })).toHaveCount(0);
  await expect(page.getByLabel("Publish on")).toHaveCount(0);

  const title = page.getByLabel("Title", { exact: true });
  await title.fill("O nás a o vlně");
  await save();
  await expect(page.getByRole("heading", { level: 1, name: "O nás a o vlně" })).toBeVisible();
  await expect(title).toHaveValue("O nás a o vlně");
  await title.fill("O nás");

  await page.getByLabel("Status", { exact: true }).selectOption("scheduled");
  await expect(page.getByLabel("Publish on")).toHaveValue(/T09:00$/);
  await save();
  await expect(page.getByRole("main").getByText("Scheduled", { exact: true })).toBeVisible();
  expect((await page.request.get(`${shop}/pages/o-nas`)).status()).toBe(404);

  await page.getByLabel("Status", { exact: true }).selectOption("published");
  await save();
  const link = page.getByRole("link", { name: "View in shop" });
  await expect(link).toHaveAttribute("href", `${shop}/pages/o-nas`);
  await expect
    .poll(async () => (await page.request.get(`${shop}/pages/o-nas`)).status(), {
      timeout: 15_000,
    })
    .toBe(200);
  await expectAccessible(page, "a published page");
});

test("a refused address opens the folded part it is in", async () => {
  await openPage(page, "Online store", "Pages");
  await page.getByRole("link", { name: "New page" }).first().click();
  await page.getByLabel("Title", { exact: true }).fill("O nás");
  await expect(page.getByLabel("Web address", { exact: true })).toBeHidden();
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText("This URL slug is already used.");
  await expect(page.getByLabel("Web address", { exact: true })).toBeVisible();
});

test("an empty header menu says what the shop shows and can start from it", async () => {
  await openPage(page, "Online store", "Menus");
  await expect(page.getByText("Your shop shows its categories here")).toBeVisible();
  await expect(page.getByText(/^Customers see: Hrnky, Talíře\./)).toBeVisible();
  await expectAccessible(page, "an empty menu");
  await page.getByRole("button", { name: "Start with the categories" }).click();
  const header = page.getByRole("list", { name: "Header" });
  await expect(header.getByRole("listitem")).toHaveCount(2);

  await page.getByRole("button", { name: "Add entry", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Add entry" });
  await dialog.getByLabel("Leads to", { exact: true }).selectOption({ label: "Page or article" });
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  await expect(dialog.getByText("Choose where the entry leads.")).toBeVisible();
  await dialog.getByLabel("Page", { exact: true }).selectOption({ label: "O nás" });
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  await page.getByRole("button", { name: "Actions: O nás" }).click();
  await page.getByRole("menuitem", { name: "Move up" }).click();

  await page.getByRole("tab", { name: "Footer" }).click();
  await expect(page.getByText("Nothing of your own in the footer yet")).toBeVisible();
  await page.getByRole("tab", { name: "Header" }).click();
  await expect(header.getByRole("button", { name: /^(Hrnky|O nás|Talíře)$/ })).toHaveText([
    "Hrnky",
    "O nás",
    "Talíře",
  ]);
  await save();
  await expect(page.getByRole("button", { name: "Save", exact: true })).toHaveCount(0);
  await expect.poll(headerLinks, { timeout: 15_000 }).toEqual(["Hrnky", "O nás", "Talíře"]);
});

test("a menu without entries gives the header back to the categories", async () => {
  for (const name of ["Hrnky", "O nás", "Talíře"]) {
    await page.getByRole("button", { name: `Actions: ${name}` }).click();
    await page.getByRole("menuitem", { name: "Remove" }).click();
  }
  await expect(page.getByText("Your shop shows its categories here")).toBeVisible();
  await save();
  await expect.poll(headerLinks, { timeout: 15_000 }).toEqual(["Hrnky", "Talíře"]);
});

test("a search without results becomes a synonym", async () => {
  sql(`INSERT INTO search_zero_results (tenant_id, day, locale, query, count)
       VALUES (${TENANT}, current_date, 'cs', 'kafáč', 7)`);
  await page.goto("/settings/search");
  const missing = page.getByRole("region", { name: "Searched but not found" });
  await expect(missing).toContainText("kafáč");
  await expect(missing).toContainText("searched 7 times");
  await missing.getByRole("button", { name: "Add synonym: kafáč" }).click();
  await expect(missing).not.toContainText("kafáč");
  const word = page.getByRole("textbox", { name: "Add a word to group 1" });
  await expect(word).toBeFocused();
  await word.fill("hrnek, Kafáč, hrníček");
  await word.press("Enter");
  const group = page.getByRole("group", { name: "Group 1" });
  await expect(group.getByRole("button", { name: /^Remove: / })).toHaveCount(3);
  await group.getByRole("button", { name: "Remove: hrníček" }).click();
  await save();
  expect(sql(`SELECT groups FROM search_synonyms WHERE tenant_id = ${TENANT}`)).toBe(
    '[["kafáč", "hrnek"]]',
  );
});

/** Pages with a list, on the shop with the most data. */
const LISTS = [
  "/themes",
  "/content/pages",
  "/content/blog",
  "/content/menus",
  "/content/redirects",
  "/settings/search",
  "/settings/recommendations",
  "/analytics",
  "/insights",
  "/experiments",
];

test("no list is wider than its frame, on a phone and beside the assistant", async ({
  browser,
}) => {
  test.setTimeout(90_000);
  const demo = await signInOwner(browser);
  await expect(demo.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
  const wide = () =>
    demo.evaluate(() =>
      Array.from(document.querySelectorAll("main table"))
        .filter((t) => t.clientWidth && !t.closest("[tabindex='0'], [inert]"))
        .filter((t) => t.scrollWidth > (t.parentElement?.clientWidth ?? 0) + 1)
        .map((t) => t.getAttribute("aria-label") ?? t.textContent?.slice(0, 40) ?? ""),
    );
  const visit = async (path: string) => {
    await demo.goto(path);
    await expect(demo.getByRole("heading", { level: 1 }).first()).toBeVisible();
    await demo.waitForLoadState("networkidle");
    for (const fold of await demo.locator("main summary").all()) await fold.click();
    return wide();
  };
  await demo.setViewportSize({ width: 390, height: 844 });
  for (const path of LISTS) {
    expect(await visit(path), `${path} at 390 px`).toEqual([]);
    expect(
      await demo.evaluate(() => document.documentElement.scrollWidth),
      `${path} at 390 px`,
    ).toBe(390);
  }
  await demo.setViewportSize({ width: 1440, height: 900 });
  for (const path of LISTS) {
    await demo.goto(path);
    await expect(demo.getByRole("heading", { level: 1 }).first()).toBeVisible();
    await demo.getByRole("button", { name: "Assistant", exact: true }).click();
    await demo.waitForLoadState("networkidle");
    expect(await wide(), `${path} beside the assistant`).toEqual([]);
  }
  await demo.context().close();
});
