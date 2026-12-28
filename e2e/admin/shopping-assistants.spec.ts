import { expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  expectAccessible,
  magicLink,
  openPage,
  run,
  screenshot,
  tooWide,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const slug = `assistants-${run}`;
const owner = `assistants-owner-${run}@example.test`;
let page: Page;

const toggle = () => page.getByRole("switch", { name: "Let shopping assistants into the shop" });
const ask = async (url: string) => {
  const res = await page.request.post(url, {
    headers: { accept: "application/json, text/event-stream" },
    data: { jsonrpc: "2.0", id: 1, method: "tools/list" },
  });
  return { status: res.status(), text: await res.text() };
};

test.beforeAll(async ({ browser }) => {
  createTenant(slug, `Assistants ${run}`, owner);
  page = await (await testContext(browser)).newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link", exact: true }).click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
});

test.afterAll(async () => {
  await page.context().close();
});

test("the owner copies the address, and switching it off closes it", async () => {
  await openPage(page, "Online store", "Shopping assistants");
  await expect(toggle()).toBeChecked();
  const address = `http://${slug}.localhost:${new URL(page.url()).port}/_p/mcp`;
  await expect(page.getByText(address, { exact: true })).toBeVisible();
  await expectAccessible(page, "shopping assistants");
  expect((await ask(address)).text).toContain("create_checkout_link");

  await toggle().press("Space");
  await expect(page.getByText(address, { exact: true })).toBeHidden();
  expect((await ask(address)).status).toBe(404);

  await toggle().press("Space");
  await expect(page.getByText(address, { exact: true })).toBeVisible();
  expect((await ask(address)).status).toBe(200);
});

test("it reads well on a phone", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await tooWide(page)).toEqual([]);
  await screenshot(page, "shopping-assistants-390");
});
