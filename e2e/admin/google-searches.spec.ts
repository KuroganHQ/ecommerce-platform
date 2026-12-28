import { expect, type Page, test } from "@playwright/test";
import {
  expectAccessible,
  openPage,
  run,
  screenshot,
  signInOwner,
  sql,
  tooWide,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const DEMO = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";
const SLUG = `e2e-hrnek-${run}`;
const BODY = JSON.stringify([
  { type: "rich_text", html: "<p>Ručně točený hrnek z kameniny, objem 300 ml.</p>" },
]);
let page: Page;
let port = "";
let property = "";

const google = (path: string, init: RequestInit) =>
  fetch(`http://mocks.localhost:${port}/google/test/sites/${encodeURIComponent(path)}`, init);
async function grant(rows: object[], days = 90, refuse?: object) {
  const res = await google(property, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ rows, days, refuse }),
  });
  expect(res.status).toBe(204);
}
const row = (path: string, query: string, impressions: number, position: number, clicks = 0) => ({
  page: `${property}${path}`,
  query,
  impressions,
  position,
  clicks,
});
const cleanUp = () => {
  sql(`DELETE FROM search_console_connections WHERE tenant_id = ${DEMO}`);
  sql(`DELETE FROM pages WHERE id IN (SELECT page_id FROM page_translations
       WHERE tenant_id = ${DEMO} AND slug LIKE 'e2e-hrnek-%')`);
};
const main = () => page.getByRole("main");
const field = () => main().getByLabel("Property");
const connect = () => main().getByRole("button", { name: "Check and connect" });
const card = (name: string) => main().getByRole("region", { name, exact: true });

test.beforeAll(async ({ browser }) => {
  cleanUp();
  sql(`WITH p AS (
         INSERT INTO pages (id, tenant_id, kind, status, published_at)
         VALUES (gen_random_uuid(), ${DEMO}, 'page', 'published', now() - interval '1 day')
         RETURNING id, tenant_id)
       INSERT INTO page_translations (tenant_id, page_id, locale, title, slug, excerpt, blocks)
       SELECT tenant_id, id, 'cs', 'Hrnek z kameniny', '${SLUG}', '', '${BODY}' FROM p`);
  page = await signInOwner(browser);
  port = new URL(page.url()).port;
  property = `http://demo.localhost:${port}/`;
  await google(property, { method: "DELETE" });
});

test.afterAll(async () => {
  await google(property, { method: "DELETE" });
  cleanUp();
  await page.context().close();
});

test("a property is refused in plain words until it is ours and we are let in", async () => {
  await openPage(page, "Analytics", "Google searches");
  await expect(main().getByText("search-console@platform.example", { exact: true })).toBeVisible();
  await expectAccessible(page, "google searches, not connected");
  await field().fill("https://www.somebody-else.example/");
  await connect().click();
  await expect(main().getByRole("alert")).toContainText("does not belong to a verified address");
  await field().fill(property);
  await field().press("Enter");
  await expect(main().getByRole("alert")).toContainText(
    "Google does not let us read this property",
  );
  await expectAccessible(page, "google searches, refused");
});

test("with too little data no page is named", async () => {
  await grant([row(`pages/${SLUG}`, "hrnek", 1, 9)], 3);
  await connect().click();
  await expect(main().getByText("Nothing can be seen yet")).toBeVisible({
    timeout: 30_000,
  });
  await expect(main().getByRole("table")).toHaveCount(0);
  await expectAccessible(page, "google searches, too early");
});

test("disconnecting deletes what was read", async () => {
  await main().getByRole("button", { name: "Disconnect" }).press("Enter");
  const ask = page.getByRole("dialog", { name: "Disconnect Google Search Console?" });
  await expectAccessible(page, "disconnect");
  await ask.getByRole("button", { name: "Disconnect" }).press("Enter");
  await expect(connect()).toBeVisible();
  expect(sql(`SELECT count(*) FROM search_console_rows WHERE tenant_id = ${DEMO}`)).toBe("0");
});

test("a page just below the first results gets a title a person approves", async () => {
  await grant([
    row(`pages/${SLUG}`, "keramický hrnek", 20, 11, 1),
    row(`pages/${SLUG}`, "jana@example.com hrnek", 20, 11),
    row("pages/there-is-no-such-page", "něco jiného", 10, 15),
  ]);
  await field().fill(property);
  await field().press("Enter");
  const hrnek = card("Hrnek z kameniny");
  await expect(hrnek).toBeVisible({ timeout: 30_000 });
  await expect(main().getByText("2 pages just below the first results")).toBeVisible();
  await expect(hrnek.getByRole("row", { name: /keramický hrnek/ })).toContainText("560");
  await expect(main().getByText("jana@example.com")).toHaveCount(0);
  const unknown = card(`demo.localhost:${port}/pages/there-is-no-such-page`);
  await expect(unknown.getByText(/No product, category or page/)).toBeVisible();
  await expect(unknown.getByRole("button")).toHaveCount(0);
  await expectAccessible(page, "google searches, pages");

  await hrnek.getByRole("button", { name: /^Suggest a title/ }).press("Enter");
  await expect(hrnek.getByText("Nothing has changed yet.", { exact: false })).toBeVisible();
  await expect(hrnek.getByText("“keramický” is in the searches", { exact: false })).toBeVisible();
  await expectAccessible(page, "google searches, proposal");
  const shop = async () => (await page.request.get(`${property}pages/${SLUG}`)).text();
  expect(await shop()).not.toContain("Ukázkový meta popis od demo AI");
  await expect(hrnek.getByRole("checkbox", { name: "SEO title (CS)" })).toBeChecked();
  const description = hrnek.getByRole("checkbox", { name: "Meta description (CS)" });
  await expect(description).not.toBeChecked();
  await expect(hrnek.getByRole("button", { name: "Approve selected (1)" })).toBeVisible();
  await description.press("Space");
  await hrnek.getByRole("button", { name: "Approve selected (2)" }).press("Enter");
  await expect(hrnek.getByText("The approved texts are saved", { exact: false })).toBeVisible();
  await expect
    .poll(shop, { timeout: 30_000 })
    .toContain("Ukázkový meta popis od demo AI: Hrnek z kameniny (keramický hrnek).");
});

test("it reads well on a phone", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await tooWide(page)).toEqual([]);
  await screenshot(page, "google-searches-390");
  await page.setViewportSize({ width: 1280, height: 800 });
});

test("a refusal later is said and the older numbers stay", async () => {
  await google(property, { method: "DELETE" });
  await main().getByRole("button", { name: "Check again" }).click();
  await expect(main().getByRole("alert")).toContainText(
    "Google does not let us read this property",
  );
  await expect(main().getByText("2 pages just below the first results")).toBeVisible();
});

test("an open proposal goes with the searches when the shop disconnects", async () => {
  await grant([row(`pages/${SLUG}`, "keramický hrnek", 20, 11, 1)]);
  await main().getByRole("button", { name: "Check again" }).click();
  await expect(main().getByRole("alert")).toHaveCount(0);
  await page.reload();
  const hrnek = card("Hrnek z kameniny");
  await hrnek.getByRole("button", { name: /^Suggest a title/ }).press("Enter");
  await expect(hrnek.getByRole("button", { name: "Approve selected (1)" })).toBeVisible();
  const proposals = () =>
    sql(`SELECT string_agg(status, ',' ORDER BY status) FROM ai_proposals
         WHERE tenant_id = ${DEMO} AND params->>'search_page' LIKE '%${SLUG}'`);
  expect(proposals()).toBe("accepted,ready");
  await main().getByRole("button", { name: "Disconnect" }).press("Enter");
  const ask = page.getByRole("dialog", { name: "Disconnect Google Search Console?" });
  await ask.getByRole("button", { name: "Disconnect" }).press("Enter");
  await expect(connect()).toBeVisible();
  expect(proposals()).toBe("accepted");
});
