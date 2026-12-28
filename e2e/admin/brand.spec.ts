import { expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  eventually,
  expectAccessible,
  magicLink,
  openPage,
  pngFixture,
  run,
  sql,
  tooWide,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const slug = `brand-${run}`;
const owner = `brand-owner-${run}@example.test`;
const TENANT = `(SELECT id FROM platform.tenants WHERE slug = '${slug}')`;
let page: Page;
let shop = "";
let checkout = "";

const name = () => page.getByLabel("Shop name");
const button = (label: string) => page.getByRole("button", { name: label, exact: true });
const preview = () => page.getByTestId("brand-preview");
const state = (text: string) =>
  expect(
    page.getByRole("region", { name: "Preview of the header" }).getByRole("status"),
  ).toHaveText(text);
const DRAFT = "Your changes, not saved yet.";
const LIVE = "This is what shoppers see now.";

async function header(url: string) {
  const html = await (await page.request.get(`${url}/`)).text();
  const bar = html.slice(html.indexOf("<header"), html.indexOf("</header>"));
  const logo = /<img [^>]*src="(\/media\/[^"]+)"/.exec(bar)?.[1];
  return { name: /<a [^>]*font-display[^>]*>([^<]*)<\/a>/.exec(bar)?.[1], logo };
}
const shows = async (seen: (h: { name?: string; logo?: string }) => boolean) => {
  await eventually(async () => seen(await header(shop)));
  await eventually(async () => seen(await header(checkout)));
};

test.beforeAll(async ({ browser }) => {
  createTenant(slug, `Brand ${run}`, owner);
  page = await (await testContext(browser)).newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await button("Email me a sign-in link").click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
  shop = `http://${slug}.localhost:${new URL(page.url()).port}`;
  checkout = shop.replace("://", "://checkout.");
});

test.afterAll(async () => {
  await page.context().close();
});

test("the owner renames the shop by keyboard and sees the header first", async () => {
  await shows((h) => h.name === `Brand ${run}`);
  await openPage(page, "Settings", "Shop", "Name and logo");
  await expect(name()).toHaveValue(`Brand ${run}`);
  await state(LIVE);
  await expect(button("Save")).toBeDisabled();

  await name().fill("Nová Kočka");
  await expect(preview()).toHaveText("Nová Kočka");
  await state(DRAFT);
  expect((await header(shop)).name, "shoppers still see the old name").toBe(`Brand ${run}`);
  await name().press("Enter");
  await expect(page.getByText("Saved. Shoppers see it within seconds.")).toBeVisible();
  await state(LIVE);
  await expect(name()).toBeFocused();
  await shows((h) => h.name === "Nová Kočka");
});

test("a logo replaces the name in the shop and in checkout", async () => {
  await page.getByLabel("Upload image").setInputFiles({
    name: "logo.png",
    mimeType: "image/png",
    buffer: pngFixture(1200, 300),
  });
  await expect(preview().getByRole("img", { name: "Nová Kočka" })).toBeVisible({ timeout: 60_000 });
  await state(DRAFT);
  await expectAccessible(page, "name and logo");
  await button("Save").press("Enter");
  await state(LIVE);
  await expect(button("Save")).toBeFocused();
  await shows((h) => !!h.logo && h.name === undefined);

  for (const origin of [shop, checkout]) {
    const { logo } = await header(origin);
    const file = await page.request.get(`${origin}${logo}`);
    expect(file.status(), origin).toBe(200);
    expect(file.headers()["content-type"], origin).toMatch(/^image\//);
  }
});

test("a logo from before stays in emails until the owner shows it in the shop", async () => {
  sql(`UPDATE email_settings SET logo_in_shop = false WHERE tenant_id = ${TENANT}`);
  await page.reload();
  await expect(page.getByText("This logo shows only in emails")).toBeVisible();
  await expect(preview()).toHaveText("Nová Kočka");
  await state(LIVE);
  await name().fill("Kočka a pes");
  await button("Save").click();
  await shows((h) => h.name === "Kočka a pes" && !h.logo);

  await name().fill("Not saved yet");
  await button("Show it in the shop too").press("Enter");
  await expect(page.getByText("This logo shows only in emails")).toBeHidden();
  await expect(page.getByLabel("Choose image")).toBeFocused();
  await expect(name(), "a save keeps what is typed elsewhere").toHaveValue("Not saved yet");
  await name().fill("Kočka a pes");
  await expect(preview().getByRole("img", { name: "Kočka a pes" })).toBeVisible();
  await shows((h) => !!h.logo);
});

test("without the logo the name is back, on a phone too", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await button("Remove").click();
  await expect(preview()).toHaveText("Kočka a pes");
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "name and logo on a phone");
  await button("Save").click();
  await shows((h) => h.name === "Kočka a pes" && !h.logo);
});

const pendingRename = async () => {
  let answer = () => {};
  const held = new Promise<void>((resolve) => {
    answer = resolve;
  });
  await page.route("**/admin/v1/brand/name", async (route) => {
    await held;
    await route.continue();
  });
  const asked = page.waitForRequest("**/admin/v1/brand/name");
  await name().press("Enter");
  await asked;
  return async () => {
    const shopsRead = page.waitForResponse("**/admin/v1/me");
    answer();
    await shopsRead;
    await page.unroute("**/admin/v1/brand/name");
  };
};

test("what the owner changes while a save is pending stays", async () => {
  const chosen = page.getByLabel("Choose image");
  await name().fill("First");
  await chosen.selectOption({ index: 1 });
  const answer = await pendingRename();
  await name().fill("First and more");
  await chosen.selectOption({ label: "None" });
  await answer();
  await expect(button("Save")).toHaveAttribute("aria-busy", "false");
  await expect(name()).toHaveValue("First and more");
  await expect(chosen).toHaveValue("");
  await state(DRAFT);
  await shows((h) => h.name === undefined && !!h.logo);
});

test("a save that answers after a change of shop leaves the other shop alone", async () => {
  createTenant(`${slug}-b`, "Other shop", owner);
  await page.setViewportSize({ width: 1280, height: 860 });
  await page.goto("/settings/brand");
  await name().fill("Late");
  const answer = await pendingRename();
  await page.getByRole("button", { name: /^Shop: / }).click();
  await page.getByRole("menuitem", { name: "Other shop", exact: true }).click();
  await expect(page).toHaveURL("/");
  await openPage(page, "Settings", "Shop", "Name and logo");
  await expect(name()).toHaveValue("Other shop");
  await answer();
  await expect(name()).toHaveValue("Other shop");
  await expect(page.getByText("Saved. Shoppers see it within seconds.")).toHaveCount(0);
  expect(sql(`SELECT name FROM platform.tenants WHERE id = ${TENANT}`)).toBe("Late");
});
