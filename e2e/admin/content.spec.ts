/** WP13a: owner content, legal readiness, feed migration and search settings. */

import { join } from "node:path";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  expectAccessible,
  magicLink,
  openPage,
  root,
  run,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });
const owner = `content-owner-${run}@example.test`;
let context: BrowserContext;
let page: Page;
async function saved() {
  await expect(page.getByText("Changes saved", { exact: true }).last()).toBeVisible();
}
async function publish() {
  await page.getByLabel("Status", { exact: true }).selectOption("published");
  await page.getByRole("button", { name: /^(Publish now|Update the live page)$/ }).click();
  await saved();
}
const unfold = (title: string) =>
  page.getByRole("main").locator("summary").filter({ hasText: title }).click();
async function addBlock(name: string) {
  await page.getByRole("button", { name: "Add block", exact: true }).click();
  await page.getByRole("menuitem", { name, exact: true }).click();
  // The menu hands focus back to its trigger as it closes; type only after that.
  await expect(page.getByRole("menu")).toBeHidden();
  await expect(page.getByRole("button", { name: "Add block", exact: true })).toBeFocused();
}

test.beforeAll(async ({ browser }) => {
  createTenant(`content-${run}`, `Content ${run}`, owner);
  context = await testContext(browser);
  page = await context.newPage();
  await useEnglish(page);
});
test.afterAll(async () => {
  await context?.close();
});

test("owner saves legal entity and installs Czech templates", async () => {
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await expect(page.getByRole("status")).toContainText(owner);
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
  await openPage(page, "Settings", "Shop", "Legal & go-live");
  await expect(page.getByText("Not complete yet", { exact: true })).toBeVisible();
  await expectAccessible(page, "content-legal");
  const form = page.getByRole("region", { name: "Company details", exact: true });
  for (const [label, value] of Object.entries({
    "Company name": "Content s.r.o.",
    "Company ID": "12345678",
    Street: "Dlouhá 1",
    City: "Praha",
    "Postal code": "11000",
    Email: "shop@example.test",
    Phone: "+420123456789",
    "Registry entry": "Městský soud v Praze, oddíl C, vložka 123",
    "Returns address": "Dlouhá 1, 11000 Praha",
  }))
    await form.getByLabel(label, { exact: true }).fill(value);
  await form.getByLabel("Country", { exact: true }).selectOption("CZ");
  await form.getByRole("button", { name: "Save", exact: true }).click();
  await saved();
  const install = page.getByRole("region", {
    name: "Legal pages from templates",
    exact: true,
  });
  await install.getByRole("checkbox", { name: "Czech", exact: true }).check();
  await install.getByRole("checkbox", { name: "Slovak", exact: true }).uncheck();
  await install.getByRole("checkbox", { name: "English", exact: true }).uncheck();
  const checklist = page.getByRole("region", { name: "Legal checklist", exact: true });
  const createMissing = checklist.getByRole("link", { name: "Create the missing pages as drafts" });
  await expect(createMissing).toHaveAttribute("href", /#legal-pages$/);
  await install.getByRole("button", { name: "Create draft legal pages", exact: true }).click();
  await expect(install.getByRole("status")).toContainText("Drafts created: 6. Already there: 0.");
  await expect(checklist.getByRole("link", { name: "View legal pages" })).toBeVisible();
  await expect(createMissing).toHaveCount(0);
});

test("publishes every finished legal page in one step", async () => {
  const drafts = page.getByRole("region", { name: "Legal pages not in the shop yet", exact: true });
  await drafts.getByRole("link", { name: "Terms", exact: true }).click();
  await page.getByRole("textbox", { name: "Body text", exact: true }).first().fill("[DOPLŇTE: x]");
  await page.getByRole("button", { name: /^Save/ }).click();
  await saved();
  await openPage(page, "Settings", "Shop", "Legal & go-live");
  await expect(drafts.getByRole("listitem")).toHaveText([
    "Privacy",
    "Cookies",
    "Withdrawal",
    "Complaints",
    "Reviews",
    "Terms (Czech): some marked details are still to be filled in",
  ]);
  await expectAccessible(page, "content-legal-drafts");
  await drafts.getByRole("button", { name: "Publish 5 pages", exact: true }).click();
  await expect(page.getByText("5 pages are in the shop", { exact: true })).toBeVisible();
  await expect(drafts.getByRole("listitem")).toHaveCount(1);
  await expect(drafts.getByRole("button")).toHaveCount(0);
  const checklist = page.getByRole("region", { name: "Legal checklist", exact: true });
  await checklist.getByRole("link", { name: "Terms (Czech)", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Obchodní podmínky", level: 1 })).toBeVisible();
});

test("publishes Terms and a CMS page with heading, rich text and FAQ", async () => {
  await openPage(page, "Online store", "Pages");
  const table = page.getByRole("table", { name: "Pages", exact: true });
  const terms = table.getByRole("row").filter({ has: page.getByText("Terms", { exact: true }) });
  await expect(terms).toBeVisible();
  await expectAccessible(page, "content-pages");
  await terms.getByRole("link").click();
  await expect(
    page.getByText("Template, not legal advice: have it reviewed by a lawyer before publishing.", {
      exact: true,
    }),
  ).toBeVisible();
  await expectAccessible(page, "content-legal-editor");
  await publish();
  await openPage(page, "Online store", "Pages");
  await page.getByRole("link", { name: "New page", exact: true }).first().click();
  await page.getByLabel("Title", { exact: true }).fill("Doprava");
  await unfold("Search engines and address");
  await expect(page.getByLabel("Web address", { exact: true })).toHaveValue("doprava");
  await addBlock("Heading");
  await page.getByLabel("Heading text", { exact: true }).fill("Doručení zboží");
  await addBlock("Text");
  await page
    .getByRole("textbox", { name: "Body text", exact: true })
    .fill("Objednávky doručujeme po celé České republice.");
  await addBlock("Questions and answers");
  await page.getByRole("button", { name: "Add question", exact: true }).click();
  await page.getByLabel("Question", { exact: true }).fill("Kdy dorazí balík?");
  await page
    .getByRole("textbox", { name: "Answer", exact: true })
    .fill("Obvykle do dvou pracovních dnů.");
  await expectAccessible(page, "content-page-editor");
  await publish();
  await expect(page.getByRole("heading", { level: 1, name: "Doprava" })).toBeVisible();
  await expect(page.getByRole("link", { name: "View published page" })).toHaveAttribute(
    "href",
    new RegExp(`^http://content-${run}\\.localhost(:\\d+)?/pages/doprava$`),
  );
  await openPage(page, "Online store", "Pages");
  await expect(
    page.getByRole("table", { name: "Pages" }).getByRole("row").filter({ hasText: "Doprava" }),
  ).toContainText("Published");
});

test("an edited cookie page keeps its template version only when the owner confirms the wording", async () => {
  const wording = "This page still says analytics covers testing page variants";
  const confirm = page.getByRole("checkbox", { name: wording, exact: true });
  const openCookies = async () => {
    await openPage(page, "Online store", "Pages");
    await page
      .getByRole("table", { name: "Pages", exact: true })
      .getByRole("row")
      .filter({ has: page.getByText("Cookies", { exact: true }) })
      .getByRole("link")
      .click();
    await expect(page.getByText("Template, not legal advice", { exact: false })).toBeVisible();
  };
  const addParagraph = async (text: string) => {
    await addBlock("Text");
    await page.getByRole("textbox", { name: "Body text", exact: true }).last().fill(text);
  };

  await openCookies();
  await expect(confirm).toBeVisible();
  await expectAccessible(page, "content-cookie-editor");
  await page.getByText(wording, { exact: true }).click();
  await expect(confirm).toBeChecked();
  await addParagraph("Doplněno se zachovaným textem o testování.");
  await publish();

  await openCookies();
  await expect(confirm).toBeVisible();
  await expect(confirm).not.toBeChecked();
  await addParagraph("Doplněno bez potvrzení.");
  await publish();

  await openCookies();
  await expect(confirm).toBeHidden();
});

test("publishes a blog post", async () => {
  await openPage(page, "Online store", "Blog");
  await expect(page.getByRole("heading", { name: "Blog", exact: true })).toBeVisible();
  await expectAccessible(page, "content-blog");
  await page.getByRole("link", { name: "New article", exact: true }).first().click();
  await page.getByLabel("Title", { exact: true }).fill("Novinky v obchodě");
  await page.getByLabel("Excerpt", { exact: true }).fill("Představujeme náš nový obchod.");
  await addBlock("Text");
  await page
    .getByRole("textbox", { name: "Body text", exact: true })
    .fill("Vítejte v našem obchodě.");
  await expectAccessible(page, "content-blog-editor");
  await publish();
  await openPage(page, "Online store", "Blog");
  await expect(
    page
      .getByRole("table", { name: "Blog" })
      .getByRole("row")
      .filter({ hasText: "Novinky v obchodě" }),
  ).toContainText("Published");
});

test("adds an address to the main menu", async () => {
  await openPage(page, "Online store", "Menus");
  await expect(page.getByRole("tab", { name: "Header" })).toHaveAttribute("aria-selected", "true");
  await expect(page.getByText("The header shows no links")).toBeVisible();
  await page.getByRole("button", { name: "Start with an empty menu" }).click();
  const dialog = page.getByRole("dialog", { name: "Add entry" });
  await dialog.getByLabel("Leads to", { exact: true }).selectOption("url");
  await dialog.getByLabel("Link URL", { exact: true }).fill("/doprava");
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  await expect(dialog.getByText("Fill in a name in at least one language.")).toBeVisible();
  await dialog.getByLabel("Name (Czech)", { exact: true }).fill("Doprava");
  await expectAccessible(page, "content-menu-entry");
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  await expect(
    page
      .getByRole("list", { name: "Header" })
      .getByRole("button", { name: "Doprava", exact: true }),
  ).toBeVisible();
  await expectAccessible(page, "content-menus");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await saved();
});

/**
 * Acceptance (WP13a): a URL import from the old shop (served by the mocks host through the
 * dev allowlist) into this new shop, published right away: products are live on the storefront,
 * searchable, and the old product URLs answer 301 to the new pages.
 */
test("URL import goes live: storefront, search and old URLs", async ({ request }) => {
  test.setTimeout(240_000);
  const host = `content-${run}.localhost`;
  // `create-tenant` registered `<slug>.localhost` (verified) for the default market.
  const token: string = await page.evaluate(async () => {
    const res = await fetch("/api/auth/token", { credentials: "same-origin" });
    return ((await res.json()) as { token: string }).token;
  });
  const tenant = await page.evaluate(() => localStorage.getItem("admin.tenant") ?? "");
  const port = new URL(page.url()).port;
  const api = `http://api.localhost:${port}/admin/v1`;
  const headers = { authorization: `Bearer ${token}`, "x-tenant-id": tenant };
  const markets = (await (await request.get(`${api}/markets`, { headers })).json()) as {
    items: { id: string; code: string }[];
  };
  const cz = markets.items.find((m) => m.code === "cz")?.id ?? "";
  const tax = await request.put(`${api}/tax-profile`, {
    headers,
    data: {
      establishment_country: "CZ",
      vat_payer: true,
      vat_id: "CZ12345678",
      sk_ic_dph: null,
      distance_sales_mode: "destination",
    },
  });
  expect(tax.status()).toBe(200);
  const list = await request.post(`${api}/price-lists`, {
    headers,
    data: { code: "czk", name: "CZK", currency: "CZK", market_ids: [cz] },
  });
  expect(list.status()).toBe(201);
  const created = await request.post(`${api}/imports`, {
    headers,
    data: {
      source: "heureka",
      market_id: cz,
      url: "http://mocks:4010/feeds/heureka-demo.xml",
      activate: true,
    },
  });
  expect(created.status()).toBe(201);
  const id = ((await created.json()) as { run: { id: string } }).run.id;
  const status = async () => {
    const res = await request.get(`${api}/imports/${id}`, { headers });
    return ((await res.json()) as { status: string }).status;
  };
  await expect.poll(status, { timeout: 60_000 }).toBe("analyzed");
  expect((await request.post(`${api}/imports/${id}/apply`, { headers })).status()).toBe(202);
  await expect.poll(status, { timeout: 180_000 }).toBe("applied");

  const shop = `http://${host}:${port}`;
  const product = await request.get(`${shop}/p/tricko-basic`);
  expect(product.status()).toBe(200);
  expect(await product.text()).toContain("Tričko Basic");
  // Imported prices carry no reduction claim (A18): no reference price on the page.
  const storefront = await context.newPage();
  await storefront.goto(`${shop}/p/tricko-basic`);
  await expect(storefront.getByRole("heading", { level: 1, name: "Tričko Basic" })).toBeVisible();
  await expect(storefront.getByText(/Nejnižší cena za 30 dní/)).toHaveCount(0);
  await storefront.close();
  const old = await request.get(`${shop}/produkt/tricko-basic-cerna-s`, { maxRedirects: 0 });
  expect(old.status()).toBe(301);
  expect(old.headers().location).toMatch(/\/p\/tricko-basic$/);
  // Import application and indexing are separate jobs. Poll the live page model
  // before the first HTML render: rendering too early caches an empty search for
  // 60 seconds, and its stale-while-revalidate refresh outlives this readiness wait.
  await expect
    .poll(
      async () => {
        const response = await request.get(`${shop}/_p/public/pages/search?q=hrnek`);
        expect(response.ok()).toBe(true);
        const model = (await response.json()) as { products: { name: string }[] };
        return model.products.some((product) => product.name.includes("Hrnek"));
      },
      { timeout: 60_000 },
    )
    .toBe(true);
  const search = await request.get(`${shop}/search?q=hrnek`);
  expect(search.status()).toBe(200);
  expect(await search.text()).toContain("Hrnek");
});

test("uploads 107 feed items, reviews the collision and applies the import", async () => {
  test.setTimeout(240_000);
  await openPage(page, "Settings", "Import", "Import from another shop");
  await page.getByRole("radio", { name: /^Heureka/ }).check();
  await page.getByRole("radio", { name: "As a file", exact: true }).check();
  await expectAccessible(page, "content-imports");
  await page
    .getByLabel("Product feed (XML file)", { exact: true })
    .setInputFiles(join(root, "fixtures/feeds/heureka-demo.xml"));
  await page.getByRole("button", { name: "Check the file", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "What the check found", exact: true }),
  ).toBeVisible({
    timeout: 120_000,
  });
  const report = page.getByRole("region", { name: "What the check found", exact: true });
  await expect(
    report
      .locator("dl > div")
      .filter({ has: page.getByRole("term").filter({ hasText: /^Products found$/ }) })
      .getByRole("definition"),
  ).toHaveText("46");
  await expect(report).toContainText("Items in the source: 107.");
  await report.getByText(/^Show conflicts/).click();
  const conflicts = report.getByRole("table", { name: "Conflicts", exact: true });
  await expect(conflicts).toContainText("The old address already leads somewhere else");
  await expect(conflicts).toContainText("sala-vlna-bordo");
  await expectAccessible(page, "content-import-detail");
  await page.getByRole("button", { name: "Import these products", exact: true }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("New products arrive as drafts");
  await dialog.getByRole("button", { name: "Import these products", exact: true }).click();
  await expect(page.getByText("Imported", { exact: true })).toBeVisible({ timeout: 120_000 });
  await expect(page.getByRole("heading", { name: "What was imported", exact: true })).toBeVisible();
  await openPage(page, "Settings", "Import", "Import from another shop");
  await expect(
    page
      .getByRole("table", { name: "Past imports" })
      .getByRole("row", { name: /^Heureka/ })
      .first(),
  ).toContainText(/46 found\s*\d+ new, \d+ changed/);
});

test("lists export channels and saves synonyms", async () => {
  await openPage(page, "Settings", "Integrations", "Export feeds");
  const table = page.getByRole("table", { name: "Export feeds", exact: true });
  for (const channel of ["Google Merchant", "Heureka", "Zboží"])
    await expect(table.getByRole("button", { name: `Copy address: ${channel}` })).toBeVisible();
  await expectAccessible(page, "content-feeds");
  await openPage(page, "Online store", "Search synonyms");
  await expect(page.getByText("No groups yet")).toBeVisible();
  await page.getByRole("button", { name: "Add group" }).click();
  const word = page.getByRole("textbox", { name: "Add a word to group 1" });
  await expect(word).toBeFocused();
  await word.fill("boty");
  await word.press("Enter");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Add at least one more word.")).toBeVisible();
  await word.fill("obuv");
  await word.press("Enter");
  await expect(page.getByText("Add at least one more word.")).toBeHidden();
  await expectAccessible(page, "content-synonyms");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await saved();
  await page.reload();
  const group = page.getByRole("group", { name: "Group 1" });
  await expect(group.getByRole("button", { name: "Remove: boty" })).toBeVisible();
  await expect(group.getByRole("button", { name: "Remove: obuv" })).toBeVisible();
});

test("creates and deletes a redirect", async () => {
  await openPage(page, "Online store", "Redirects");
  await expect(page.getByRole("heading", { name: "Redirects", exact: true })).toBeVisible();
  const form = page.getByRole("form", { name: "New redirect" });
  await page.getByRole("button", { name: "New redirect" }).click();
  await form.getByLabel("Old address").fill("/stara-akce");
  await form.getByLabel("New address").fill("/pages/doprava");
  await form.getByRole("button", { name: "Add", exact: true }).click();
  const row = page.getByRole("row").filter({ hasText: "/stara-akce" });
  await expect(row).toContainText("/pages/doprava");
  await expect(row).toContainText("Permanent");
  await expectAccessible(page, "redirects");
  // Invalid targets are refused with the API's explanation.
  await page.getByRole("button", { name: "New redirect" }).click();
  await form.getByLabel("Old address").fill("/x");
  await form.getByLabel("New address").fill("https://evil.example");
  await form.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByRole("alert")).toContainText("same shop");
  await row.getByRole("button", { name: "Actions: /stara-akce" }).click();
  await page.getByRole("menuitem", { name: "Delete" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(row).toHaveCount(0);
});
