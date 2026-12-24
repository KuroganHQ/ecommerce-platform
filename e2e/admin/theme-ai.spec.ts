/**
 * WP24 AI theme editing against the seeded demo shop after `make theme-build`, with the fake
 * provider (no API key; spec §16 M3): a prompt → the scripted agent edits the home page and
 * writes a functional check → the real sandboxed build + gates (incl. that check) → the
 * revision cannot be published before the run is accepted → accept → publish → the storefront
 * shows the change → rolling back restores it.
 *
 * One full build runs for real: the spec takes a few minutes.
 */

import { randomBytes } from "node:crypto";
import { type BrowserContext, expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import { magicLink, sql as querySql, useEnglish } from "./support.ts";

test.describe.configure({ mode: "serial" });
const owner = "owner@lnen.example";
const port = process.env.HTTP_PORT ?? "8080";
const shop = `http://demo.localhost:${port}`;
const DEMO = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";
let context: BrowserContext;
let page: Page;

function sql(query: string): string[] {
  return querySql(query)
    .split("\n")
    .map((l) => l.trim())
    .filter(Boolean);
}

test.beforeAll(async ({ browser }) => {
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
  await context?.close();
});

test("a prompt becomes a checked AI revision that is accepted, published and rolled back", async () => {
  test.setTimeout(15 * 60_000);
  const live = sql(
    `SELECT r.number FROM theme_active a JOIN theme_revisions r ON r.id = a.revision_id WHERE a.tenant_id = ${DEMO}`,
  )[0];
  const prompt = `Doprava zdarma od 1 500 Kč <b>{${randomBytes(3).toString("hex")}}</b>`;
  const note = `AI edit: ${prompt}`;

  await page.goto("/themes");
  const ai = page.getByRole("region", { name: /Change with AI/ });
  await expect(ai.getByText("Demo AI")).toBeVisible();
  await ai.getByRole("textbox", { name: "What should change?" }).fill(prompt);
  await ai.getByRole("button", { name: "Prepare the change" }).click();

  // The run: tool steps, a real build + gates (the agent's functional check included).
  const run = ai.getByRole("article").filter({ hasText: prompt });
  const preview = run.getByRole("region", { name: /^Preview of version \d+$/ });
  await expect(preview.getByText("Checks still running")).toBeVisible({ timeout: 5 * 60_000 });
  await expect(preview.locator("iframe").contentFrame().locator("[data-ai-edit]")).toHaveText(note);
  await expect(run.getByRole("button", { name: /Accept|Publish/ })).toHaveCount(0);
  await expect(run.getByRole("heading").getByText("Ready for review")).toBeVisible({
    timeout: 12 * 60_000,
  });
  await expect(preview.getByText("Passed all checks")).toBeVisible();
  await expect(run.getByText(/Version \d+ passed all checks\./)).toBeVisible();
  await run.locator("summary").filter({ hasText: "Show the steps and the code" }).click();
  for (const step of ["Checked the code", "Ran the checks", "We checked the speed"])
    await expect(run.getByText(step)).toBeVisible();
  const diff = run.getByRole("region", { name: "Changes in the code" });
  await expect(diff).toContainText("+++ b/src/pages/index.astro");
  await expect(diff).toContainText("data-ai-edit");
  await expect(diff).toContainText("+++ b/checks/ai-edit.spec.ts");
  const [number, functional, versionId = ""] =
    sql(
      `SELECT r.number || '|' || (SELECT s->>'status' FROM jsonb_array_elements(r.checks->'steps') s
                                WHERE s->>'name' = 'functional') || '|' || r.id
     FROM ai_theme_runs a JOIN theme_revisions r ON r.id = a.revision_id
     WHERE a.tenant_id = ${DEMO} ORDER BY a.id DESC LIMIT 1`,
    )[0]?.split("|") ?? [];
  expect(functional).toBe("passed");

  // Not publishable before the run is accepted.
  const newVersion = page.getByRole("region", { name: "New version" });
  await expect(page.getByText(`Version ${number} is ready to publish`)).toHaveCount(0);
  const versionAction = async (n: string | undefined, action: string) => {
    await page.getByRole("button", { name: `Actions: Version ${n}`, exact: true }).click();
    await page.getByRole("menuitem", { name: action, exact: true }).click();
  };
  await page
    .locator("summary")
    .filter({ hasText: /^Show all versions/ })
    .click();
  const history = page.getByRole("table", { name: "Version history" });
  await expect(
    history
      .getByRole("row")
      .filter({ hasText: `Version ${number}` })
      .getByText("Ready for review"),
  ).toBeVisible();
  await page.getByRole("button", { name: `Actions: Version ${number}`, exact: true }).click();
  await expect(page.getByRole("menuitem", { name: "Preview" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Publish" })).toHaveCount(0);
  await page.keyboard.press("Escape");
  const refused = await page.evaluate(async (id) => {
    const answer = await (await fetch("/api/auth/token", { credentials: "same-origin" })).json();
    const res = await fetch(
      `http://api.localhost:${location.port}/admin/v1/themes/revisions/${id}/publish`,
      {
        method: "POST",
        headers: {
          authorization: `Bearer ${(answer as { token: string }).token}`,
          "x-tenant-id": localStorage.getItem("admin.tenant") ?? "",
        },
      },
    );
    return { status: res.status, code: ((await res.json()) as { code: string }).code };
  }, versionId);
  expect(refused).toEqual({ status: 409, code: "ai_run_not_accepted" });

  await run.getByRole("button", { name: "Accept" }).click();
  await expect(run.getByText(`Accepted as version ${number}.`)).toBeVisible();
  const shopPage = await context.newPage();
  await shopPage.goto(shop);
  await expect(shopPage.locator("[data-ai-edit]")).toHaveCount(0);
  await expect(newVersion).toContainText(`Version ${number} is ready to publish`);
  await run.getByRole("button", { name: "Publish" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish" }).click();
  await expect(page.getByText(`Version ${number} is live.`)).toBeVisible();
  await shopPage.reload();
  await expect(shopPage.locator("[data-ai-edit]")).toHaveText(note);

  // Roll back to what was live before.
  await versionAction(live, "Go back to this version");
  await page.getByRole("dialog").getByRole("button", { name: "Go back to this version" }).click();
  await expect(page.getByText(`Version ${live} is live.`)).toBeVisible();
  await shopPage.reload();
  await expect(shopPage.locator("[data-ai-edit]")).toHaveCount(0);
  const audit = sql(
    `SELECT string_agg(DISTINCT action, ',' ORDER BY action) FROM audit_log
     WHERE tenant_id = ${DEMO} AND action LIKE 'theme.ai_run_%'`,
  );
  expect(audit[0]).toBe("theme.ai_run_accepted,theme.ai_run_started");
});
