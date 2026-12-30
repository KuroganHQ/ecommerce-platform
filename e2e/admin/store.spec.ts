/** Online store pages (SHOP-166): what a shop owner sees and does on Pages, Menus and Synonyms. */
import { expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  emptyPage,
  expectAccessible,
  magicLink,
  openPage,
  run,
  signInOwner,
  sql,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const slug = `online-store-${run}`;
const owner = `online-store-owner-${run}@example.test`;
const TENANT = `(SELECT id FROM platform.tenants WHERE slug = '${slug}')`;
let page: Page;
let shop = "";

const saved = () => expect(page.getByText("Changes saved", { exact: true }).last()).toBeVisible();
const save = async (button: string | RegExp = "Save") => {
  await page.getByRole("button", { name: button, exact: true }).click();
  await saved();
};

async function holdNext(
  method: string,
  url: string,
): Promise<{ sent: Promise<void>; release: () => void }> {
  let release = () => {};
  let markSent = () => {};
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  const sent = new Promise<void>((resolve) => {
    markSent = resolve;
  });
  await page.route(url, async (route) => {
    if (route.request().method() !== method) return route.fallback();
    markSent();
    await gate;
    await route.continue();
    await page.unroute(url);
  });
  return { sent, release };
}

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
  await emptyPage(page, "O nás");
  await expect(page.getByRole("heading", { level: 1, name: "O nás" })).toBeVisible();
  await expect(page.getByRole("link", { name: "View published page" })).toHaveCount(0);

  const title = page.getByLabel("Title", { exact: true });
  await page.locator("summary").filter({ hasText: "Title and address" }).click();
  await title.fill("O nás a o vlně");
  await save("Save title and address");
  await expect(page.getByRole("heading", { level: 1, name: "O nás a o vlně" })).toBeVisible();
  await title.fill("O nás");
  await save("Save title and address");

  await page.getByRole("button", { name: "Publish later", exact: true }).click();
  await expect(page.getByLabel("Publish on")).toHaveValue(/T09:00$/);
  await page.getByRole("button", { name: "Publish on this date", exact: true }).click();
  await expect(
    page.getByRole("main").locator("header").getByText("Scheduled", { exact: true }),
  ).toBeVisible();
  expect((await page.request.get(`${shop}/pages/o-nas`)).status()).toBe(404);

  await page.getByRole("button", { name: "Take out of the shop", exact: true }).click();
  const question = page.getByRole("dialog");
  await question.getByRole("button", { name: "Take out of the shop", exact: true }).click();
  await page.getByRole("button", { name: "Publish page", exact: true }).click();
  const link = page.getByRole("link", { name: "View published page" });
  await expect(link).toHaveAttribute("href", `${shop}/pages/o-nas`);
  await expect
    .poll(async () => (await page.request.get(`${shop}/pages/o-nas`)).status(), {
      timeout: 15_000,
    })
    .toBe(200);
  await expectAccessible(page, "a published page");
});

test("a refused address opens the folded part it is in", async () => {
  await emptyPage(page, "Kontakt");
  await page.locator("summary").filter({ hasText: "Title and address" }).click();
  await expect(page.getByLabel("Web address", { exact: true })).toBeHidden();
  await page.getByLabel("Title", { exact: true }).fill("");
  await page.getByRole("button", { name: "Save title and address", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText("Fill in the title in this language: Czech.");
  await page.getByLabel("Title", { exact: true }).fill("O nás");
  await page.getByRole("button", { name: "Save title and address", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText("This URL slug is already used.");
  await expect(page.getByLabel("Web address", { exact: true })).toBeVisible();
});

test("an article has its date before it is published", async () => {
  await openPage(page, "Online store", "Blog");
  await page.getByRole("link", { name: "New article" }).first().click();
  const date = page.getByLabel("Date of the article");
  await expect(date).toHaveValue("");
  await page.getByLabel("Title", { exact: true }).fill("Jak pečovat o vlnu");
  await date.fill("2026-01-15T10:00");
  await save("Save draft");
  await expect(page.getByRole("heading", { level: 1, name: "Jak pečovat o vlnu" })).toBeVisible();
  await expect(date).toHaveValue("2026-01-15T10:00");
  await expect(page.getByRole("button", { name: "Save draft" })).toBeVisible();
});

test("an article whose later date was cleared is public after Publish now", async () => {
  await page.goto("/content/blog/new");
  await page.getByLabel("Title", { exact: true }).fill("Zimní novinky");
  const status = page.getByLabel("Status", { exact: true });
  await status.selectOption("scheduled");
  await save(/^Publish on /);
  await status.selectOption("draft");
  await page.getByLabel("Date of the article").fill("");
  await status.selectOption("published");
  await save("Publish now");
  await expect(
    page.getByRole("main").locator("header").getByText("Published", { exact: true }),
  ).toBeVisible();
  await expect
    .poll(async () => (await page.request.get(`${shop}/blog/zimni-novinky`)).status(), {
      timeout: 15_000,
    })
    .toBe(200);
});

test("a refused Publish now takes the time of the next try", async () => {
  await page.goto("/content/blog/new");
  await page.getByLabel("Title", { exact: true }).fill("Jarní novinky");
  await save("Save draft");
  const url = "**/admin/v1/pages/*";
  const times: string[] = [];
  await page.route(url, async (route) => {
    if (route.request().method() !== "PUT") return route.fallback();
    times.push((route.request().postDataJSON() as { published_at: string }).published_at);
    if (times.length > 1) return route.fallback();
    await route.fulfill({
      status: 409,
      contentType: "application/problem+json",
      json: { type: "about:blank", title: "Conflict", status: 409, code: "slug_taken" },
    });
  });
  await page.getByLabel("Status", { exact: true }).selectOption("published");
  const publish = page.getByRole("button", { name: "Publish now" });
  await publish.click();
  await expect(page.getByRole("alert")).toHaveText("This URL slug is already used.");
  const date = page.getByLabel("Date of the article");
  await expect(date).toHaveValue("");
  await publish.click();
  await saved();
  await page.unroute(url);
  await expect(date).not.toHaveValue("");
  expect(times).toHaveLength(2);
  const [first = "", second = ""] = times;
  expect(Date.parse(second)).toBeGreaterThan(Date.parse(first));
});

test("on a phone the visibility of a page is one tap away", async () => {
  await page.goto("/content/blog/new");
  await page.setViewportSize({ width: 390, height: 500 });
  const status = page.getByLabel("Status", { exact: true });
  await expect(status).not.toBeInViewport();
  await page.getByRole("button", { name: "Visibility and cover" }).click();
  await expect(status).toBeInViewport();
  await page.setViewportSize({ width: 1280, height: 720 });
});

test("an empty header menu says what the shop shows and can start from it", async () => {
  await openPage(page, "Online store", "Menus");
  await expect(page.getByText("Your shop shows its categories here")).toBeVisible();
  await expect(
    page.getByText(
      "Customers see: Hrnky, Talíře. A menu of your own replaces the categories here.",
    ),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: "Start with an empty menu" })).toBeVisible();
  await expectAccessible(page, "an empty menu");
  await page.getByRole("button", { name: "Start with a copy of the categories" }).click();
  const header = page.getByRole("list", { name: "Header" });
  await expect(header.getByRole("listitem")).toHaveCount(2);

  await page.getByRole("button", { name: "Add entry", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Add entry" });
  await dialog.getByLabel("Leads to", { exact: true }).selectOption({ label: "Page or article" });
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  await expect(dialog.getByText("Choose where the entry leads.")).toBeVisible();
  await dialog.getByLabel("Page", { exact: true }).selectOption({ label: "O nás" });
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  await page.getByRole("button", { name: "Change order" }).click();
  const up = page.getByRole("button", { name: "Move up: O nás" });
  await up.click();
  await expect(up).toBeFocused();
  await expectAccessible(page, "changing the order of a menu");
  await page.getByRole("button", { name: "Done", exact: true }).click();
  await expect(up).toHaveCount(0);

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
  await expect(
    page.getByText(
      "If you save the menu without entries, the header will show your categories again.",
    ),
  ).toBeVisible();
  await save();
  await expect(page.getByText("Your shop shows its categories here")).toBeVisible();
  await expect.poll(headerLinks, { timeout: 15_000 }).toEqual(["Hrnky", "Talíře"]);
});

test("a header menu saved empty is not taken for the categories", async () => {
  await api("PUT", "/admin/v1/menus/main", { items: [] });
  await expect.poll(headerLinks, { timeout: 15_000 }).toEqual([]);
  await page.goto("/content/menus");
  await expect(page.getByText("The menu is empty; the header shows no links")).toBeVisible();
  await expect(page.getByText("Your shop shows its categories here")).toHaveCount(0);
  await expectAccessible(page, "a menu saved empty");
  await page.getByRole("button", { name: "Show the categories again" }).click();
  await saved();
  await expect(page.getByText("Your shop shows its categories here")).toBeVisible();
  await expect.poll(headerLinks, { timeout: 15_000 }).toEqual(["Hrnky", "Talíře"]);
});

test("a menu entry added while the menu is being saved stays", async () => {
  await api("PUT", "/admin/v1/menus/footer", {
    items: [{ label_i18n: { cs: "Doprava" }, link: { type: "url", url: "/doprava" } }],
  });
  await page.goto("/content/menus");
  await page.getByRole("tab", { name: "Footer" }).click();
  const footer = page.getByRole("list", { name: "Footer" });
  const addLink = async (name: string) => {
    await page.getByRole("button", { name: "Add entry", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "Add entry" });
    await dialog.getByLabel("Leads to", { exact: true }).selectOption("url");
    await dialog.getByLabel("Link URL", { exact: true }).fill("/kontakt");
    await dialog.getByLabel("Name (Czech)", { exact: true }).fill(name);
    await dialog.getByRole("button", { name: "Add", exact: true }).click();
  };
  await addLink("Kontakt");
  const { sent, release } = await holdNext("PUT", "**/admin/v1/menus/footer");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await sent;
  await addLink("Velikosti");
  release();
  await saved();
  await expect(footer.getByRole("button", { name: /^(Doprava|Kontakt|Velikosti)$/ })).toHaveText([
    "Doprava",
    "Kontakt",
    "Velikosti",
  ]);
  await save();
  await page.reload();
  await page.getByRole("tab", { name: "Footer" }).click();
  await expect(footer.getByRole("button", { name: "Velikosti", exact: true })).toBeVisible();
});

test("a menu knows the names of its products without asking for each", async () => {
  const [one, two] = [
    "0190a0b0-0000-7000-8000-000000000001",
    "0190a0b0-0000-7000-8000-000000000002",
  ];
  const asked: string[] = [];
  await page.route("**/admin/v1/products/*", (route) => {
    asked.push(route.request().url());
    return route.fallback();
  });
  await page.route("**/admin/v1/menus", async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const link = (id: string) => ({ label_i18n: {}, link: { type: "product", id }, children: [] });
    await route.fulfill({
      response: await route.fetch(),
      json: {
        items: [
          {
            id: one,
            handle: "main",
            items: [link(one), link(two)],
            targets: [{ id: one, name: { cs: "Hrnek s uchem" } }],
            updated_at: new Date().toISOString(),
          },
        ],
      },
    });
  });
  await page.goto("/content/menus");
  const rows = page.getByRole("list", { name: "Header" }).getByRole("listitem");
  await expect(rows.first()).toContainText("Hrnek s uchem");
  await expect(rows.nth(1)).toContainText("No longer exists");
  expect(asked).toEqual([]);
  await page.unroute("**/admin/v1/menus");
  await page.unroute("**/admin/v1/products/*");
});

test("products added to a menu are not asked for one by one", async () => {
  const asked: string[] = [];
  await page.route("**/admin/v1/products/*", (route) => {
    asked.push(route.request().url());
    return route.fallback();
  });
  await page.route("**/admin/v1/products?*", (route) =>
    route.fulfill({
      json: {
        items: ["Hrnek s uchem", "Miska"].map((cs, i) => ({
          id: `0190a0b0-0000-7000-8000-00000000000${i + 1}`,
          name: { cs },
          status: "active",
          variant_count: 1,
        })),
        next_cursor: null,
      },
    }),
  );
  await page.goto("/content/menus");
  await page.getByRole("tab", { name: "Footer" }).click();
  const footer = page.getByRole("list", { name: "Footer" });
  for (const name of ["Hrnek s uchem", "Miska"]) {
    await page.getByRole("button", { name: "Add entry", exact: true }).click();
    const dialog = page.getByRole("dialog", { name: "Add entry" });
    await dialog.getByLabel("Leads to", { exact: true }).selectOption("product");
    await dialog.getByText(name, { exact: true }).click();
    await dialog.getByRole("button", { name: "Add", exact: true }).click();
    await expect(footer.getByRole("button", { name, exact: true })).toBeVisible();
  }
  expect(asked).toEqual([]);
  await page.unroute("**/admin/v1/products?*");
  await page.unroute("**/admin/v1/products/*");
  await page.getByRole("button", { name: "Discard changes" }).click();
});

test("without a recorded search nothing is said about what customers found", async () => {
  await page.goto("/settings/search");
  const searches = page.getByRole("region", { name: "Searches with no results" });
  await expect(searches).toContainText(
    "No search without a result was recorded in the last 30 days.",
  );
});

test("a search without results becomes a synonym", async () => {
  sql(`INSERT INTO search_zero_results (tenant_id, day, locale, query, count)
       VALUES (${TENANT}, current_date, 'cs', 'kafáč', 7)`);
  await page.goto("/settings/search");
  const missing = page.getByRole("region", { name: "Searches with no results" });
  await expect(missing).toContainText("kafáč");
  await expect(missing).toContainText("searched 7 times");
  await missing.getByRole("button", { name: "Add synonym: kafáč" }).click();
  await expect(missing).toContainText("In your groups, save to use it");
  await expect(missing).not.toContainText("No search without a result");
  const word = page.getByRole("textbox", { name: "Add a word to group 1" });
  await expect(word).toBeFocused();
  await word.fill("hrnek, Kafáč, hrníček");
  await page.getByRole("button", { name: "Add a word to group 1" }).click();
  const group = page.getByRole("group", { name: "Group 1" });
  await expect(group.getByRole("button", { name: /^Remove: / })).toHaveCount(3);
  await group.getByRole("button", { name: "Remove: hrníček" }).click();
  await save();
  expect(sql(`SELECT groups FROM search_synonyms WHERE tenant_id = ${TENANT}`)).toBe(
    '[["kafáč", "hrnek"]]',
  );
  await expect(missing).toContainText("Already in your groups");
});

test("a word added while the synonyms are being saved stays", async () => {
  await api("PUT", "/admin/v1/search/synonyms", { groups: [["kafáč", "hrnek"]] });
  await page.goto("/settings/search");
  const group = page.getByRole("group", { name: "Group 1" });
  const word = group.getByRole("textbox", { name: "Add a word to group 1" });
  const add = async (text: string) => {
    await word.fill(text);
    await word.press("Enter");
    await expect(group.getByRole("button", { name: `Remove: ${text}` })).toBeVisible();
  };
  await add("šálek");
  const { sent, release } = await holdNext("PUT", "**/admin/v1/search/synonyms");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await sent;
  await add("koflík");
  release();
  await saved();
  await expect(group.getByRole("button", { name: "Remove: koflík" })).toBeVisible();
  await save();
  expect(sql(`SELECT groups FROM search_synonyms WHERE tenant_id = ${TENANT}`)).toBe(
    '[["kafáč", "hrnek", "šálek", "koflík"]]',
  );
});

test("a search without results can join a group there already is", async () => {
  sql(`INSERT INTO search_zero_results (tenant_id, day, locale, query, count)
       VALUES (${TENANT}, current_date, 'cs', 'kalíšek', 2)`);
  await page.goto("/settings/search");
  await page.getByRole("button", { name: "Add synonym: kalíšek" }).click();
  const dialog = page.getByRole("dialog", { name: "Add “kalíšek”" });
  await expectAccessible(page, "placing a synonym");
  await dialog
    .getByLabel("Which words mean the same?")
    .selectOption({ label: "kafáč, hrnek, šálek, koflík" });
  await dialog.getByRole("button", { name: "Add", exact: true }).click();
  const group = page.getByRole("group", { name: "Group 1" });
  await expect(group.getByRole("button", { name: "Remove: kalíšek" })).toBeVisible();
  await page.getByRole("button", { name: "Discard changes" }).click();
});

test("the redirect form opens from its button once there is a redirect", async () => {
  await page.goto("/content/redirects");
  const form = page.getByRole("form", { name: "New redirect" });
  await expect(form.getByText("The part after your domain, starting with /.")).toHaveCount(2);
  await form.getByLabel("Redirect type").selectOption({ label: "Temporary" });
  await expect(
    form.getByText(/Search engines treat the move as temporary \(302\)\.$/),
  ).toBeVisible();
  await form.getByLabel("Old address").fill("/vanoce");
  await form.getByLabel("New address").fill("/c/hrnky");
  await form.getByRole("button", { name: "Add", exact: true }).click();
  await expect(page.getByRole("row").filter({ hasText: "/vanoce" })).toContainText("Temporary");
  await expect(form).toHaveCount(0);
  await page.getByRole("button", { name: "New redirect" }).click();
  await expect(form.getByLabel("Old address")).toBeFocused();
  await expectAccessible(page, "redirect form");
});

test("recommendations say what fills the gaps and try only what is saved", async () => {
  await page.goto("/settings/recommendations");
  await expect(page.getByRole("link", { name: "Go to Products" })).toHaveAttribute(
    "href",
    "/products",
  );
  await expect(page.getByText(/^Free places are filled with best sellers, then/)).toBeVisible();
  const status = page.getByRole("status").filter({ hasText: "Uses the saved settings." });
  const saveFirst = "Uses the saved settings. Save first to test your changes.";
  const show = page.getByRole("button", { name: "Show products" });
  await expect(status).toHaveText("Uses the saved settings.");
  await page.getByText("Best sellers", { exact: true }).click();
  await expect(
    page.getByText(
      "After you save, free places will be filled with the newest products. “Seasonal” can still bring what sold best in this month last year.",
    ),
  ).toBeVisible();
  await expect(status).toHaveText(saveFirst);
  await expectAccessible(page, "changed recommendations");
  const order = page.getByText(/^Tried in this order: /);
  await show.click();
  await expect(order).toContainText("Best sellers");
  await save();
  await expect(status).toHaveText("Uses the saved settings.");
  await expect(order).not.toContainText("Best sellers");
});

test("recommendation settings follow the server until they are edited", async () => {
  const other = await page.context().newPage();
  await other.clock.install();
  await other.goto("/settings/recommendations");
  const together = other.getByRole("checkbox", { name: "Bought together" });
  await expect(together).toBeChecked();
  const stored = await api<Record<string, unknown>>("GET", "/admin/v1/recommendations/settings");
  await api("PUT", "/admin/v1/recommendations/settings", { ...stored, bought_together: false });
  await openPage(other, "Online store", "Redirects");
  await other.clock.fastForward(31_000);
  await openPage(other, "Online store", "Recommendations");
  await expect(together).not.toBeChecked();
  await expect(other.getByText("Save first to test your changes.")).toHaveCount(0);
  await expect(other.getByRole("button", { name: "Show products" })).toBeEnabled();
  await other.close();
});

test("a recommendation switched while the settings are being saved stays switched", async () => {
  await page.goto("/settings/recommendations");
  await page.getByText("Seasonal", { exact: true }).click();
  const { sent, release } = await holdNext("PUT", "**/admin/v1/recommendations/settings");
  await page.getByRole("button", { name: "Save", exact: true }).click();
  await sent;
  await page.getByText("Recently viewed", { exact: true }).click();
  release();
  await saved();
  await expect(page.getByRole("checkbox", { name: "Seasonal" })).not.toBeChecked();
  await expect(page.getByRole("checkbox", { name: "Recently viewed" })).not.toBeChecked();
  await expect(page.getByText("Save first to test your changes.")).toBeVisible();
});

test("an empty list of insights says what it does not know", async () => {
  await page.goto("/insights");
  await expect(page.getByText("Nothing to look at now")).toBeVisible();
  await expect(
    page.getByText("Each check needs enough visits before it can say anything."),
  ).toBeVisible();
});

test("a prepared test shows today's text beside the new one", async () => {
  await page.goto("/experiments");
  await page.getByRole("link", { name: "New test" }).first().click();
  await page.getByLabel("What version A is compared with").selectOption("hero");
  await page.getByRole("tab", { name: "Czech" }).click();
  await page.getByLabel("Headline", { exact: true }).fill("Teplo na celou zimu");
  await expectAccessible(page, "new test");
  await page.getByRole("button", { name: "Prepare for later" }).click();
  const row = page.getByRole("table", { name: "Czech" }).getByRole("row", { name: /^Headline/ });
  await expect(row.getByRole("cell")).toHaveText(["Nová kolekce", "Teplo na celou zimu"]);
  await expect(page.getByText("We cannot say yet how long it would take")).toBeVisible();
  await expectAccessible(page, "a prepared test");
});

const LISTS = [
  "/themes",
  "/themes/edit",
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
