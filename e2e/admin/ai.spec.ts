/**
 * Note: every run raises the demo shop's SK T-shirt prices by 5 %.
 */

import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  assistant,
  dockerExec,
  expectAccessible,
  magicLink,
  newChat,
  sql as querySql,
  run,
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
  JOIN price_lists pl ON pl.id = vp.price_list_id AND pl.code = 'eur'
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
  await expect(page.getByRole("heading", { name: "Edit product" })).toBeVisible();
  await newChat(page);
  return id ?? "";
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
  await expect(page.getByRole("heading", { name: "Overview", exact: true })).toBeVisible();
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
  await page.getByRole("button", { name: "Write with assistant: Description" }).click();
  await expect(panel.getByText("Write the description of this product in Czech.")).toBeVisible();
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
  await page
    .getByRole("button", { name: "Write with assistant: SEO title and meta description" })
    .click();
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

test("translates the product into two languages and keeps glossary terms", async () => {
  await page.goto("/settings/ai");
  await expect(page.getByRole("heading", { name: "AI", exact: true })).toBeVisible();
  await expect(page.getByText(/of 2,000,000 tokens/)).toBeVisible();
  const glossary = page.getByRole("region", { name: "Glossary" });
  const existing = await glossary.getByLabel(/^Term \d+$/).count();
  let found = false;
  for (let i = 1; i <= existing; i++)
    if ((await glossary.getByLabel(`Term ${i}`, { exact: true }).inputValue()) === "Lnen & Co.")
      found = true;
  if (!found) {
    await glossary.getByRole("button", { name: "Add term" }).click();
    await glossary.getByLabel(`Term ${existing + 1}`, { exact: true }).fill("Lnen & Co.");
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
  await page.getByRole("button", { name: "Translate with assistant: English" }).click();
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
  await expect(field("Title")).toHaveValue(title);
  await page.getByRole("tab", { name: "EN" }).click();
  await newChat(page);
  await replyWithProposal({ type: "page", id: created.id });
  await page.getByRole("button", { name: "Translate with assistant: English" }).click();
  await expect(assistant(page).getByText("Translate this page into English.")).toBeVisible();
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
  await page.getByLabel("Menu handle").selectOption(handle);
  await expect(field("Label (cs)")).toHaveValue(`Domů ${run}`);
  await newChat(page);
  await replyWithProposal({ type: "menu", id: handle });
  await page.getByRole("button", { name: "Translate with assistant: English" }).click();
  await expect(assistant(page).getByText("Translate this menu into English.")).toBeVisible();
  await card()
    .getByRole("button", { name: /^Approve selected/ })
    .click({ timeout: 30_000 });
  await expect(field("Label (en)")).toHaveValue(`Domů ${run} [en]`);
  await page.unrouteAll();
});

test("bulk edit: raise T-shirt prices by 5 % in SK after preview and confirmation", async () => {
  const before = prices();
  expect(before.size).toBeGreaterThan(0);
  await openProduct();
  const price = page
    .getByRole("main")
    .getByRole("textbox", { name: /^Price \(EUR\)/ })
    .first();
  const shown = await price.inputValue();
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
  await expect(price, "the open product shows its new price").not.toHaveValue(shown);

  const after = prices();
  for (const [variant, amount] of before)
    expect(after.get(variant), variant).toBe(Math.round((amount * 105) / 100));
  // Price history: the change started a new price interval (the old one is kept).
  const [variant] = [...after.keys()];
  const fresh = sql(`SELECT count(*) FROM price_intervals pi
    JOIN price_lists pl ON pl.id = pi.price_list_id AND pl.code = 'eur'
    WHERE pi.variant_id = '${variant}' AND pi.valid_from > now() - interval '5 minutes'`);
  expect(Number(fresh[0])).toBeGreaterThan(0);
  const audit = sql(`SELECT action FROM audit_log WHERE tenant_id = ${DEMO}
    AND at > now() - interval '5 minutes' AND action IN
      ('ai.bulk_plan.confirmed', 'variant_prices.upserted', 'ai.bulk_plan.applied')`);
  expect(audit).toContain("ai.bulk_plan.confirmed");
  expect(audit).toContain("ai.bulk_plan.applied");
  expect(audit.filter((a) => a === "variant_prices.upserted").length).toBeGreaterThanOrEqual(count);
});

test("a used-up allowance is explained, and the request can be sent again", async () => {
  setQuota(1);
  await openProduct();
  const panel = assistant(page);
  await page
    .getByRole("button", { name: "Write with assistant: SEO title and meta description" })
    .click();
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
