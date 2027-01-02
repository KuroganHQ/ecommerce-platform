/**
 * Note: every run raises the demo shop's SK T-shirt prices by 5 %.
 */

import { type BrowserContext, expect, type Page, type Request, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  assistant,
  dockerExec,
  expectAccessible,
  hold,
  magicLink,
  newChat,
  openPage,
  sql as querySql,
  run,
  typeAt,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });
const owner = "owner@lnen.example";
const productName = "Tričko s dlouhým rukávem";
const API = `http://api.localhost:${process.env.HTTP_PORT ?? "8080"}`;
let context: BrowserContext;
let page: Page;

/** Superadmin override of the demo shop's AI allowance (`undefined` = plan default). */
function setQuota(tokens?: number): void {
  const extra = tokens === undefined ? [] : ["--tokens", String(tokens)];
  dockerExec("api", ["/usr/local/bin/api", "admin", "set-ai-quota", "--tenant", "demo", ...extra]);
}

/** One query as the database superuser (checks only; RLS does not apply). */
function sql(query: string): string[] {
  return querySql(query)
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
}

const DEMO = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";
const TSHIRT_PRICES = `
  SELECT vp.variant_id || '|' || vp.amount_minor FROM variant_prices vp
  JOIN price_lists pl ON pl.id = vp.price_list_id AND pl.currency = 'EUR'
  JOIN variants v ON v.id = vp.variant_id
  WHERE vp.tenant_id = ${DEMO} AND v.product_id IN (
    SELECT pc.product_id FROM product_categories pc
    JOIN category_translations ct ON ct.category_id = pc.category_id
    WHERE ct.locale = 'cs' AND ct.slug = 'trika')
  ORDER BY 1`;

function prices(): Map<string, number> {
  return new Map(
    sql(TSHIRT_PRICES).map((l) => {
      const [id, amount] = l.split("|");
      return [id ?? "", Number(amount)];
    }),
  );
}

const SEO_LINK = "Write with assistant: SEO title and meta description";
const SEO_REQUEST = "Write the SEO title and meta description of this product in Czech.";

const card = () => assistant(page).getByRole("region", { name: /./ }).last();
const field = (name: string) => page.getByRole("main").getByRole("textbox", { name, exact: true });

async function api(method: string, path: string, body?: unknown): Promise<unknown> {
  const answer = await page.evaluate(
    async ([url, verb, payload]) => {
      const { token } = await (await fetch("/api/auth/token")).json();
      const res = await fetch(url, {
        method: verb,
        headers: {
          authorization: `Bearer ${token}`,
          "content-type": "application/json",
          "x-tenant-id": localStorage.getItem("admin.tenant") ?? "",
        },
        body: payload,
      });
      return { ok: res.ok, status: res.status, text: await res.text() };
    },
    [`${API}${path}`, method, body === undefined ? undefined : JSON.stringify(body)] as const,
  );
  expect(answer.ok, `${method} ${path}: ${answer.status} ${answer.text}`).toBe(true);
  return answer.text ? JSON.parse(answer.text) : null;
}

async function openProduct(): Promise<string> {
  const id = sql(`SELECT p.id FROM products p JOIN product_translations t ON t.product_id = p.id
    WHERE p.tenant_id = ${DEMO} AND t.locale = 'cs' AND t.name = '${productName}' LIMIT 1`)[0];
  await page.goto(`/products/${id}`);
  await expect(page.getByRole("heading", { name: productName, level: 1 })).toBeVisible();
  await newChat(page);
  return id ?? "";
}

const unfold = (title: string) =>
  page.getByRole("main").locator("summary").filter({ hasText: title }).click();
const message = () => assistant(page).getByRole("textbox", { name: "Message" });
const compareAt = () =>
  page
    .getByRole("main")
    .getByRole("textbox", { name: /^Compare-at \(EUR\)/ })
    .first();
const price = () =>
  page
    .getByRole("main")
    .getByRole("textbox", { name: /^Regular price \(EUR\)/ })
    .first();

async function sendRequest(link: string, request: string): Promise<void> {
  await page.getByRole("button", { name: link }).click();
  await expect(message()).toHaveValue(request);
  await message().press("Enter");
  await expect(
    assistant(page).getByRole("region", { name: "Conversation" }).getByText(request).last(),
  ).toBeVisible();
}

async function applyHeldPlan(request: string): Promise<() => void> {
  let held = true;
  await page.route(/\/admin\/v1\/ai\/bulk-plans\/[^/]+$/, async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const response = await route.fetch();
    const body = await response.json();
    if (held && body.status === "applied") body.status = "applying";
    return route.fulfill({ response, json: body });
  });
  await message().fill(request);
  await message().press("Enter");
  const apply = { name: /^Apply to \d+ products$/ };
  await card().getByRole("button", apply).click({ timeout: 30_000 });
  await page.getByRole("dialog").getByRole("button", apply).click();
  await expect(card()).toContainText("Applying");
  return () => {
    held = false;
  };
}

async function replyWithProposal(entity: { type: string; id: string }): Promise<void> {
  const proposal = (await api("POST", "/admin/v1/ai/proposals", {
    kind: "translate",
    entity_type: entity.type,
    entity_id: entity.id,
    locale: "cs",
    target_locales: ["en"],
    tone: "neutral",
    length: "medium",
  })) as { id: string };
  await page.route(/\/admin\/v1\/ai\/conversations(\/|$)/, async (route) => {
    if (route.request().method() === "OPTIONS") return route.continue();
    const response = await route.fetch();
    const body = await response.json();
    for (const m of body.messages ?? [])
      if (m.role === "assistant" && m.reply.status === "done")
        m.prepared = [{ kind: "proposal", id: proposal.id }];
    return route.fulfill({ response, json: body });
  });
}

test.beforeAll(async ({ browser }) => {
  setQuota();
  context = await testContext(browser);
  page = await context.newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await expect(page.getByRole("status")).toContainText(owner);
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
});

test.afterAll(async () => {
  setQuota();
  await context?.close();
});

test("writes a description that is approved per field and shown in the open form", async () => {
  await openProduct();
  const panel = assistant(page);
  await expect(panel.getByText("Demo AI")).toBeVisible();
  const own = `Own short text ${run}`;
  await field("Short description").fill(own);
  await field("Description").fill(`Own description ${run}`);
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();

  const saves: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "PUT" && r.url().includes("/admin/v1/products/")) saves.push(r.url());
  });
  await sendRequest(
    "Write with assistant: Description",
    "Write the description of this product in Czech.",
  );
  const changes = panel.getByRole("list", { name: "Proposed changes" });
  await expect(changes).toBeVisible({ timeout: 30_000 });
  await expect(card()).toContainText("Needs approval");
  await expect(card()).toContainText("Nothing has changed yet.");
  await expect(card().getByRole("link", { name: productName })).toBeVisible();
  await expect(changes.getByText(`Own description ${run}`)).toBeVisible();
  await expect(changes.getByText(/ukázkový popis od demo AI \(neutral, medium\)/)).toBeVisible();
  expect(saves).toEqual([]);
  await expectAccessible(page, "text card");

  // Kobalte checkboxes: the visually hidden input is toggled through its label.
  await card().locator("label").filter({ hasText: "Short description (CS)" }).click();
  await expect(card().getByRole("checkbox", { name: "Short description (CS)" })).not.toBeChecked();
  await card().getByRole("button", { name: "Approve selected (1)" }).click();
  await expect(page.getByText("Texts saved")).toBeVisible();
  await expect(card()).toContainText("The approved texts are saved.");
  await expect(field("Description")).toContainText("ukázkový popis od demo AI (neutral, medium)");
  await expect(field("Short description")).toHaveValue(own);
  const marks = page.getByRole("list", { name: "AI-generated fields" });
  await expect(marks.getByText("AI-generated: Description (CS)")).toBeVisible();
  await expect(marks.getByText("AI-generated: Short description (CS)")).toBeHidden();
  const audit = sql(
    `SELECT count(*) FROM audit_log WHERE tenant_id = ${DEMO} AND action = 'ai.proposal.accepted'`,
  );
  expect(Number(audit[0])).toBeGreaterThan(0);

  await page.reload();
  await page.getByRole("button", { name: "Assistant", exact: true }).click();
  await expect(card()).toContainText("Saved");
});

test("a text changed in the meantime is reported and not overwritten", async () => {
  await openProduct();
  await unfold("Search engines");
  await sendRequest(SEO_LINK, SEO_REQUEST);
  await expect(card().getByRole("checkbox", { name: "SEO title (CS)" })).toBeVisible({
    timeout: 30_000,
  });
  await field("SEO title").fill(`Own title ${run}`);
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();

  await card().getByRole("button", { name: "Approve selected (2)" }).click();
  await expect(card()).toContainText("Out of date");
  await expect(card().getByRole("alert")).toContainText("so nothing was saved");
  await expect(field("SEO title")).toHaveValue(`Own title ${run}`);
  await expectAccessible(page, "out-of-date card");

  await card().getByRole("button", { name: "Ask again" }).click();
  await expect(card()).toContainText(`Own title ${run}`, { timeout: 30_000 });
  await card().getByRole("button", { name: "Approve selected (2)" }).click();
  await expect(card()).toContainText("The approved texts are saved.");
  await expect(field("SEO title")).not.toHaveValue(`Own title ${run}`);
  await expect(page.getByText("AI-generated: SEO title (CS)")).toBeVisible();
});

/** Approves a text while the prices are being saved, then answers the save; the reload waits. */
async function approveDuringSave(refuse: boolean) {
  const id = await openProduct();
  await unfold("Search engines");
  await field("SEO title").fill(`Before approval ${run}`);
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await sendRequest(SEO_LINK, SEO_REQUEST);
  const approve = card().getByRole("button", { name: /^Approve selected/ });
  await expect(approve).toBeVisible({ timeout: 30_000 });

  const puts = await hold(page, "**/price-lists/*/prices", "PUT");
  const typed = String(Number(await price().inputValue()) + 1);
  await price().fill(typed);
  await page.getByRole("button", { name: "Save product" }).click();
  await puts.asked();
  await approve.click();
  await expect(card()).toContainText("The approved texts are saved.");
  const reload = await hold(page, `**/admin/v1/products/${id}`, "GET");
  puts.answer({ refuse });
  await reload.asked();
  return { reload, typed };
}

test("a text approved while a refused save runs is shown, and nothing typed meanwhile is lost", async () => {
  const { reload, typed } = await approveDuringSave(true);
  const brand = await field("Brand").inputValue();
  await typeAt(page, field("Brand"), "XYZ");
  await expect(field("Brand"), "locked until the reload is answered").toHaveValue(brand);
  await expect(page.getByRole("button", { name: "Save product" })).toBeDisabled();
  await expect(price()).toHaveValue(typed);
  reload.answer();
  await expect(field("SEO title")).not.toHaveValue(`Before approval ${run}`);
  await expect(price()).toHaveValue(typed);
  await expect(price()).toBeFocused();
  await expect(page.getByText("these prices are not")).toBeVisible();
  await page.unrouteAll();
});

test("a reload that fails after a save gives the form back", async () => {
  const { reload, typed } = await approveDuringSave(false);
  const saveButton = page.getByRole("button", { name: "Save product" });
  await expect(saveButton).toBeDisabled();
  reload.answer({ refuse: true });
  await expect(
    changedNotice().filter({ hasText: "may have changed this product" }),
    "the approved text is not in the form",
  ).toContainText("can overwrite an approved text");
  await expect(saveButton).toBeEnabled();
  await expect(saveButton).toBeFocused();
  await expect(price()).toHaveValue(Number(typed).toFixed(2));
  await field("Short description").fill(`After the reload ${run}`);
  await expect(page.getByText(/^Unsaved changes: texts/)).toBeVisible();
  await page.unrouteAll();
});

test("a text approved while the product itself is refused is announced before the next save", async () => {
  const id = await openProduct();
  await unfold("Search engines");
  await field("SEO title").fill(`Before refusal ${run}`);
  await page.getByRole("button", { name: "Save product" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await sendRequest(SEO_LINK, SEO_REQUEST);
  const approve = card().getByRole("button", { name: /^Approve selected/ });
  await expect(approve).toBeVisible({ timeout: 30_000 });

  const notice = changedNotice().filter({ hasText: "may have changed this product" });
  const puts = await hold(page, `**/admin/v1/products/${id}`, "PUT");
  await field("Short description").fill(`Kept text ${run}`);
  await page.getByRole("button", { name: "Save product" }).click();
  await puts.asked();
  await approve.click();
  await expect(card()).toContainText("The approved texts are saved.");
  await expect(notice).toHaveCount(0);
  puts.answer({ refuse: true });
  await expect(notice).toContainText("can overwrite an approved text");
  await expect(field("Short description")).toHaveValue(`Kept text ${run}`);
  await page.unrouteAll();
  await notice.getByRole("button", { name: "Load the saved version" }).click();
  await expect(field("SEO title")).not.toHaveValue(`Before refusal ${run}`);
  await expect(notice).toHaveCount(0);
});

test("translates the product into two languages and keeps glossary terms", async () => {
  await page.goto("/settings/ai");
  await expect(page.getByRole("heading", { name: "AI", exact: true })).toBeVisible();
  await page.getByText("Show what used it").click();
  await expect(page.getByText(/of 2,000,000/)).toBeVisible();
  const glossary = page.getByRole("region", { name: "Glossary" });
  const existing = await glossary.getByLabel(/^Word \d+$/).count();
  let found = false;
  for (let i = 1; i <= existing; i++)
    if ((await glossary.getByLabel(`Word ${i}`, { exact: true }).inputValue()) === "Lnen & Co.")
      found = true;
  if (!found) {
    await glossary.getByRole("button", { name: "Add a word" }).click();
    await glossary.getByLabel(`Word ${existing + 1}`, { exact: true }).fill("Lnen & Co.");
    await glossary.getByRole("button", { name: "Save", exact: true }).click();
    await expect(page.getByText("Changes saved").last()).toBeVisible();
  }
  await expectAccessible(page, "ai-settings");

  await openProduct();
  const panel = assistant(page);
  await panel.getByRole("button", { name: "Translate this product into Slovak" }).click();
  await expect(card().getByRole("checkbox", { name: "Name (SK)" })).toBeVisible({
    timeout: 30_000,
  });
  const text = (locale: string) =>
    card()
      .getByRole("listitem")
      .filter({ hasText: new RegExp(`^Description \\(${locale}\\)`) });
  await expect(text("SK")).toContainText("Lnen & Co.");
  await expect(card().getByText("Check before approving")).toBeHidden();
  await card().getByRole("button", { name: "Discard" }).click();
  await expect(card()).toContainText("Nothing was changed.");
  await expect(card()).toContainText("Discarded");

  await page.getByRole("tab", { name: /English/ }).click();
  await sendRequest("Translate with assistant: English", "Translate this product into English.");
  await expect(card().getByRole("checkbox", { name: "Name (EN)" })).toBeVisible({
    timeout: 30_000,
  });
  await expect(text("EN")).toContainText("Lnen & Co.");
  await expect(card().getByText("Check before approving")).toBeHidden();
  await card()
    .getByRole("button", { name: /^Approve selected/ })
    .click();
  await expect(page.getByText("Texts saved")).toBeVisible();
  await expect(
    page.getByRole("tabpanel", { name: "English" }).getByRole("textbox", { name: "Name" }),
  ).toHaveValue(`${productName} [en]`);
  await expect(page.getByText("AI-generated: Name (EN)")).toBeVisible();
});

test("an open content page and an open menu show their approved translation", async () => {
  const title = `Stránka asistenta ${run}`;
  const created = (await api("POST", "/admin/v1/pages", {
    kind: "page",
    status: "draft",
    translations: [{ locale: "cs", title, slug: `asistent-${run}`, blocks: [] }],
  })) as { id: string };
  await page.goto(`/content/pages/${created.id}`);
  await page.locator("summary").filter({ hasText: "Title and address" }).click();
  await expect(field("Title")).toHaveValue(title);
  const titles = page.getByRole("region", { name: "Title and address" });
  await titles.getByRole("tab", { name: "English" }).click();
  await newChat(page);
  await replyWithProposal({ type: "page", id: created.id });
  await sendRequest("Translate with assistant: English", "Translate this page into English.");
  await card()
    .getByRole("button", { name: /^Approve selected/ })
    .click({ timeout: 30_000 });
  await expect(field("Title")).toHaveValue(`${title} [en]`);
  await expect(page.getByText("AI-generated: Title (EN)")).toBeVisible();
  await page.unrouteAll();
  await api("DELETE", `/admin/v1/pages/${created.id}`);

  const handle = "e2e-assistant";
  await api("PUT", `/admin/v1/menus/${handle}`, {
    items: [{ link: { type: "url", url: "/" }, label_i18n: { cs: `Domů ${run}` }, children: [] }],
  });
  await page.goto("/content/menus");
  await page.getByRole("tab", { name: handle }).click();
  const entry = (name: string) =>
    page.getByRole("list", { name: handle }).getByRole("button", { name, exact: true });
  await expect(entry(`Domů ${run}`)).toBeVisible();
  await newChat(page);
  await replyWithProposal({ type: "menu", id: handle });
  await sendRequest("Translate with assistant: English", "Translate this menu into English.");
  await card()
    .getByRole("button", { name: /^Approve selected/ })
    .click({ timeout: 30_000 });
  await entry(`Domů ${run} [en]`).click();
  const dialog = page.getByRole("dialog", { name: "Edit entry" });
  await expect(dialog.getByLabel("Name (English)")).toHaveValue(`Domů ${run} [en]`);
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await page.unrouteAll();
});

const changedNotice = () => page.getByRole("main").getByRole("alert");

test("bulk edit: raise T-shirt prices by 5 % in SK after preview and confirmation", async () => {
  const before = prices();
  expect(before.size).toBeGreaterThan(0);
  await openProduct();
  const shown = await price().inputValue();
  await unfold("Compare-at prices");
  await compareAt().fill("999");
  const panel = assistant(page);
  await panel
    .getByRole("textbox", { name: "Message" })
    .fill("Raise prices of T-shirts by 5 % in SK");
  await panel.getByRole("button", { name: "Send" }).click();
  const matching = card().getByText(/^\d+ matching products$/);
  await expect(matching).toBeVisible({ timeout: 30_000 });
  const count = Number((await matching.textContent())?.split(" ")[0]);
  const products = Number(
    sql(`SELECT count(DISTINCT pc.product_id) FROM product_categories pc
         JOIN category_translations ct ON ct.category_id = pc.category_id
         WHERE pc.tenant_id = ${DEMO} AND ct.locale = 'cs' AND ct.slug = 'trika'`)[0],
  );
  expect(count).toBe(products);
  await expect(card().getByText("Change prices in SK by +5 %")).toBeVisible();
  await expect(card()).toContainText("Nothing has changed yet.");
  await expect(card()).toContainText("Price changes ask you to confirm your sign-in first.");
  const preview = card().getByRole("table", { name: "Preview (first products)" });
  await expect(preview.getByRole("cell", { name: /EUR/ }).first()).toBeVisible();
  await expectAccessible(page, "ai-bulk-preview");
  // The preview is a dry run.
  expect(prices()).toEqual(before);

  await card()
    .getByRole("button", { name: `Apply to ${count} products` })
    .click();
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: `Apply to ${count} products` }).click();
  await expect(card().getByText(`Done: ${count} products changed, 0 skipped.`)).toBeVisible({
    timeout: 60_000,
  });
  await expect(price()).toHaveValue(shown);
  await changedNotice().getByRole("button", { name: "Load the saved version" }).click();
  await expect(price(), "the open product shows its new price").not.toHaveValue(shown);
  await expect(compareAt(), "loading the saved version drops what was typed").not.toHaveValue(
    "999",
  );
  await expect(changedNotice()).toHaveCount(0);

  const after = prices();
  for (const [variant, amount] of before)
    expect(after.get(variant), variant).toBe(Math.round((amount * 105) / 100));
  // Price history: the change started a new price interval (the old one is kept).
  const [variant] = [...after.keys()];
  const fresh = sql(`SELECT count(*) FROM price_intervals pi
    JOIN price_lists pl ON pl.id = pi.price_list_id AND pl.currency = 'EUR'
    WHERE pi.variant_id = '${variant}' AND pi.valid_from > now() - interval '5 minutes'`);
  expect(Number(fresh[0])).toBeGreaterThan(0);
  const audit = sql(`SELECT action FROM audit_log WHERE tenant_id = ${DEMO}
    AND at > now() - interval '5 minutes' AND action IN
      ('ai.bulk_plan.confirmed', 'variant_prices.upserted', 'ai.bulk_plan.applied')`);
  expect(audit).toContain("ai.bulk_plan.confirmed");
  expect(audit).toContain("ai.bulk_plan.applied");
  expect(audit.filter((a) => a === "variant_prices.upserted").length).toBeGreaterThanOrEqual(count);
});

test("a bulk change that ends with the panel closed is announced on the open product", async () => {
  await openProduct();
  const shown = await price().inputValue();
  await unfold("Compare-at prices");
  await compareAt().fill("999");
  const finish = await applyHeldPlan("Lower prices of T-shirts by 1 % in SK");
  await assistant(page).getByRole("button", { name: "Close assistant" }).click();
  await expect(assistant(page)).toHaveCount(0);
  await expect(price()).toHaveValue(shown);
  finish();
  await expect(
    page.getByRole("status").filter({ hasText: /Done: \d+ products changed, 0 skipped\./ }),
  ).toBeVisible();
  await expect(changedNotice()).toContainText("may have changed this product");
  await expect(price()).toHaveValue(shown);

  await page.getByRole("button", { name: "Save product" }).click();
  await expect(
    price(),
    "a typed compare-at price does not hold on to the old price",
  ).not.toHaveValue(shown);
  await expect(compareAt()).toHaveValue("999.00");
  await page.unrouteAll();
});

test("a bulk change is still followed after the page is loaded again", async () => {
  const id = await openProduct();
  const finish = await applyHeldPlan("Raise prices of T-shirts by 1 % in SK");
  const announced = page
    .getByRole("status")
    .filter({ hasText: /Done: \d+ products changed, 0 skipped\./ });
  await page.route(`**/admin/v1/products/${id}`, async (route) => {
    await expect(announced).toBeVisible();
    await route.fallback();
  });
  await page.reload();
  finish();
  await expect(announced).toBeVisible();
  await expect(page.getByRole("heading", { name: productName, level: 1 })).toBeVisible();
  await expect(assistant(page)).toHaveCount(0);
  await expect(changedNotice()).toContainText("may have changed this product");
  await page.unrouteAll();
});

test("a bulk change that did not fit into the shop's plan says so and leads to the plans", async () => {
  const refusal = { what: "products", used: 500, allowed: 500, needed: 1, plan: "grow" };
  await openProduct();
  await page.route(/\/admin\/v1\/ai\/bulk-plans\/[^/]+$/, async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const response = await route.fetch();
    const body = await response.json();
    if (body.status === "ready")
      Object.assign(body, {
        status: "applied",
        progress: { done: 1, skipped: 2, total: 3, refusal },
      });
    return route.fulfill({ response, json: body });
  });
  await message().fill("Raise prices of T-shirts by 1 % in SK");
  await message().press("Enter");
  await expect(card()).toContainText("Done: 1 products changed, 2 skipped.", { timeout: 30_000 });
  await expect(card()).toContainText("Your plan allows 500 active products and you have 500.");
  await expect(card().getByRole("link", { name: "See the plans" })).toHaveAttribute(
    "href",
    "/billing",
  );
  await expectAccessible(page, "bulk change over the plan");
  await page.unrouteAll();
});

test("a prepared bulk change can be discarded", async () => {
  const before = prices();
  await openProduct();
  await message().fill("Raise prices of T-shirts by 5 % in SK");
  await message().press("Enter");
  await card().getByRole("button", { name: "Discard" }).click({ timeout: 30_000 });
  await expect(card()).toContainText("Nothing was changed.");
  await expect(card().getByRole("button")).toHaveCount(0);
  await expectAccessible(page, "discarded bulk change");
  await page.reload();
  await page.getByRole("button", { name: "Assistant", exact: true }).click();
  await expect(card()).toContainText("Nothing was changed.");
  expect(prices()).toEqual(before);
});

test("the end of a bulk change keeps unsaved edits and says the product may have changed", async () => {
  const id = await openProduct();
  const brand = field("Brand");
  const old = await brand.inputValue();
  const setBrand = (value: string) =>
    sql(`UPDATE products SET brand = '${value.replaceAll("'", "''")}' WHERE id = '${id}'`);
  await field("Short description").fill(`Unsaved text ${run}`);
  await price().fill("77.70");
  const finish = await applyHeldPlan("Raise prices of T-shirts by 1 % in SK");
  setBrand(`Changed elsewhere ${run}`);
  finish();
  const notice = changedNotice();
  await expect(notice).toContainText("may have changed this product");
  await expect(brand).toHaveValue(old);
  await expect(card()).toContainText("Done: ");
  await expect(field("Short description")).toHaveValue(`Unsaved text ${run}`);
  await expect(price()).toHaveValue("77.70");
  await expectAccessible(page, "product that may have changed");

  await page.getByRole("button", { name: "Save product" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await expect(price(), "saving keeps the typed price").toHaveValue("77.70");
  await expect(brand).toHaveValue(`Changed elsewhere ${run}`);
  await expect(notice).toHaveCount(0);

  await page.reload();
  await expect(brand).toHaveValue(`Changed elsewhere ${run}`);
  await expect(field("Short description")).toHaveValue(`Unsaved text ${run}`);
  setBrand(old);
  await page.unrouteAll();
});

test("a field's request waits in the message box with the product it belongs to", async () => {
  const id = await openProduct();
  const chip = assistant(page).getByText(/^Sees: /);
  await expect(chip).toContainText(productName);
  const first = (await chip.textContent()) ?? "";
  const sent: { message: string; context?: { page: string; id?: string } }[] = [];
  const record = (r: Request) => {
    if (r.method() === "POST" && r.url().includes("/ai/conversations")) sent.push(r.postDataJSON());
  };
  page.on("request", record);
  await message().fill("Be brief.");
  await unfold("Search engines");
  await page.getByRole("button", { name: SEO_LINK }).click();
  const request = `Be brief.\n${SEO_REQUEST}`;
  await expect(message()).toHaveValue(request);
  await expect(message()).toBeFocused();
  expect(await message().evaluate((el: HTMLTextAreaElement) => el.selectionStart)).toBe(
    request.length,
  );
  await expect(chip).toHaveText(first);

  await openPage(page, "Products");
  const other = page
    .getByRole("main")
    .getByRole("table")
    .getByRole("link")
    .filter({ hasNotText: productName })
    .first();
  const next = (await other.textContent()) ?? "";
  await other.click();
  await expect(page.getByRole("heading", { name: next, level: 1 })).toBeVisible();
  await expect(chip).toHaveText(first);
  expect(sent).toEqual([]);

  await message().press("Enter");
  await expect(chip).toHaveText(`Sees: ${next}`);
  expect(sent).toEqual([{ message: request, context: { page: "products", id } }]);
  await expect(card().getByRole("link", { name: productName })).toBeVisible({ timeout: 30_000 });

  await openPage(page, "Orders");
  await expect(chip).toHaveText("Sees: Orders");
  await page.goBack();
  await unfold("Search engines");
  await page.getByRole("button", { name: SEO_LINK }).click();
  await openPage(page, "Orders");
  await expect(chip).toHaveText(`Sees: ${next}`);
  await message().fill("");
  await expect(chip).toHaveText("Sees: Orders");
  page.off("request", record);
});

test("a prepared text that fails is announced once", async () => {
  let failed = false;
  await page.route(/\/admin\/v1\/ai\/proposals\/[^/]+$/, async (route) => {
    if (route.request().method() !== "GET") return route.fallback();
    const response = await route.fetch();
    const end = failed ? { status: "failed", error: "ai_unavailable" } : { status: "pending" };
    return route.fulfill({ response, json: { ...(await response.json()), changes: [], ...end } });
  });
  await openProduct();
  const status = assistant(page).getByRole("status").first();
  await status.evaluate((el) => {
    const said: string[] = [];
    Object.assign(window, { said });
    new MutationObserver(() => said.push(el.textContent ?? "")).observe(el, {
      childList: true,
      characterData: true,
      subtree: true,
    });
  });
  const failures = () =>
    page.evaluate(
      () =>
        (Reflect.get(window, "said") as string[]).filter((s) =>
          s.startsWith("The texts could not be prepared."),
        ).length,
    );
  await message().fill(SEO_REQUEST);
  await message().press("Enter");
  await expect(card()).toContainText("Preparing", { timeout: 30_000 });
  await expect(status).toContainText("I prepared the text.", { timeout: 30_000 });
  failed = true;
  await expect(card()).toContainText("Not prepared");
  await expect(status).toContainText("The texts could not be prepared.");
  expect(await failures()).toBe(1);

  await message().fill(SEO_REQUEST);
  await message().press("Enter");
  await expect(card()).toContainText("Not prepared", { timeout: 30_000 });
  await expect.poll(failures).toBe(2);
  await expect(status).toContainText("The texts could not be prepared.");
  await page.unrouteAll();
});

test("a used-up allowance is explained, and the request can be sent again", async () => {
  setQuota(1);
  await openProduct();
  const panel = assistant(page);
  await unfold("Search engines");
  await sendRequest(SEO_LINK, SEO_REQUEST);
  await expect(panel.getByRole("region", { name: "Conversation" })).toContainText(
    "has used up its AI allowance for this month",
    { timeout: 30_000 },
  );
  await expectAccessible(page, "failed reply");
  await panel.getByRole("link", { name: "See AI usage" }).click();
  await expect(page.getByRole("alert")).toContainText("monthly AI allowance is used up");

  setQuota();
  await panel.getByRole("button", { name: "Send again" }).click();
  await expect(card()).toContainText("Needs approval", { timeout: 30_000 });
  await card().getByRole("button", { name: "Discard" }).click();
  await expect(card()).toContainText("Discarded");
});
