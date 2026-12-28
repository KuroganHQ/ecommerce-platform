import { expect, type Page, test } from "@playwright/test";
import { tabTo } from "../keyboard";
import {
  dockerExec,
  env,
  expectAccessible,
  newShop,
  openPage,
  run,
  sql,
  tooWide,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const slug = `dom-${run}`;
const PLATFORM = `${slug}.localhost`;
const HOST = `www.${slug}.example`;
const CHECKOUT = `checkout.${HOST}`;
const TARGET = env("DOMAIN_CNAME_TARGET", "shops.localhost");
const port = env("HTTP_PORT", "8080");

let page: Page;

const row = (host: string) =>
  page
    .getByRole("main")
    .getByRole("listitem")
    .filter({ has: page.getByRole("heading", { name: host, exact: true }) });
const dialog = () => page.getByRole("dialog");
const heading = (host: string) => page.getByRole("heading", { name: host, exact: true });

function mock(path: string, body: unknown) {
  dockerExec("mocks", [
    "node",
    "-e",
    `fetch("http://127.0.0.1:4010${path}", {
       method: "PUT",
       headers: { "content-type": "application/json" },
       body: process.argv[1],
     }).then((r) => { if (!r.ok) process.exit(1); })`,
    JSON.stringify(body),
  ]);
}
const record = (name: string, type: string, ...records: string[]) =>
  mock("/dns/records", { name, type, records });

const letCheckAgain = () =>
  sql(`UPDATE platform.domains SET checked_at = checked_at - interval '1 minute'
       WHERE hostname = '${HOST}'`);

test.beforeAll(async ({ browser }) => {
  page = await newShop(browser, slug);
});

test.afterAll(async () => {
  await page?.context().close();
});

test("an owner connects a domain by keyboard and reads what is wrong", async () => {
  record(HOST, "A", "198.51.100.7");
  await openPage(page, "Settings", "Shop", "Domains");
  await expect(row(PLATFORM)).toContainText("Shoppers use this address.");
  await expectAccessible(page, "domains-start");

  await tabTo(page, page.getByRole("button", { name: "Connect a domain" }));
  await page.keyboard.press("Enter");
  await tabTo(page, dialog().getByLabel("Domain"));
  await page.keyboard.type(`${slug}.example`);
  await page.keyboard.press("Enter");
  await expect(dialog().getByRole("alert")).toContainText("Connect it with www");
  await expect(dialog().getByLabel("Domain")).toBeFocused();
  await page.keyboard.press("ControlOrMeta+a");
  await page.keyboard.type(`https://WWW.${slug}.example/contact`);
  await page.keyboard.press("Enter");
  await expect(dialog()).toBeHidden();
  await expect(heading(HOST)).toBeFocused();

  const records = row(HOST).getByRole("list", { name: "DNS records" }).getByRole("listitem");
  await expect(records).toHaveCount(3);
  await expect(records.nth(0)).toContainText(`_commerce-verification.${HOST}`);
  await expect(records.nth(0)).toContainText("Not found", { timeout: 20_000 });
  await expect(records.nth(1)).toContainText("Different value");
  await expect(records.nth(1)).toContainText("Found instead: 198.51.100.7");
  await expect(records.nth(2)).toContainText(CHECKOUT);
  await expect(row(HOST)).toContainText("Waiting for DNS");
  await expect(row(HOST).getByRole("button", { name: /main address/ })).toHaveCount(0);
  await expectAccessible(page, "domains-waiting");
});

test("with the right records it waits for the certificate, then works", async () => {
  const token = sql(`SELECT verification_token FROM platform.domains WHERE hostname = '${HOST}'`);
  record(`_commerce-verification.${HOST}`, "TXT", `commerce-verification=${token.trim()}`);
  record(HOST, "CNAME", TARGET);
  record(CHECKOUT, "CNAME", TARGET);
  letCheckAgain();
  const checkNow = row(HOST).getByRole("button", { name: "Check now" });
  await tabTo(page, checkNow);
  await page.keyboard.press("Enter");
  await expect(row(HOST)).toContainText("Waiting for the certificate", { timeout: 20_000 });
  await expect(checkNow).toBeFocused();
  await expect(page.getByRole("status").filter({ hasText: HOST })).toHaveText(
    `${HOST}: Waiting for the certificate`,
  );
  await page.keyboard.press("Enter");
  await expect(row(HOST).getByRole("alert")).toContainText("Try again in half a minute");
  await expect(checkNow).toBeFocused();

  for (const host of [HOST, CHECKOUT]) mock("/certificates", { host, valid: true });
  letCheckAgain();
  await page.keyboard.press("Enter");
  await expect(row(HOST)).toContainText(
    `This address opens the shop too. The main address is ${PLATFORM}.`,
    { timeout: 20_000 },
  );
  await expect(checkNow).toBeFocused();
  await expect(row(HOST).getByRole("alert")).toHaveCount(0);
});

test("the main domain takes over: the old address leads to it", async ({ request }) => {
  await tabTo(page, row(HOST).getByRole("button", { name: "Make it the main address" }));
  await page.keyboard.press("Enter");
  await expect(dialog()).toContainText("A cart that is not in the checkout yet stays");
  await expectAccessible(page, "domains-main-dialog");
  await tabTo(page, dialog().getByRole("button", { name: "Make it the main address" }));
  await page.keyboard.press("Enter");
  await expect(dialog()).toBeHidden();
  await expect(heading(HOST)).toBeFocused();
  await expect(row(HOST)).toContainText("The market's other working addresses lead here.");
  await expect(row(PLATFORM)).toContainText(`Shoppers who open this address are sent to ${HOST}.`);

  const old = `http://${PLATFORM}:${port}`;
  const main = `http://${HOST}:${port}`;
  await expect
    .poll(
      async () => {
        const res = await request.get(`${old}/c/x?sort=price`, { maxRedirects: 0 });
        return `${res.status()} ${res.headers().location}`;
      },
      { timeout: 70_000 },
    )
    .toBe(`301 ${main}/c/x?sort=price`);
  const feeds = await request.get(`${old}/sitemap.xml`, { maxRedirects: 0 });
  expect(feeds.headers().location).toBe(`${main}/sitemap.xml`);
  const cart = await request.get(`${old}/_p/cart`, { maxRedirects: 0 });
  expect(cart.status()).toBe(200);
  const checkout = await request.get(`http://checkout.${PLATFORM}:${port}/checkout`, {
    maxRedirects: 0,
  });
  expect(checkout.headers().location ?? "").not.toContain(HOST);
});

test("it reads well on a phone and in Czech and Slovak", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  for (const [locale, sent] of [
    ["cs", `Kdo otevře tuto adresu, je přesměrován na ${HOST}.`],
    ["sk", `Kto otvorí túto adresu, je presmerovaný na ${HOST}.`],
  ] as const) {
    const phone = await page.context().newPage();
    await phone.setViewportSize({ width: 390, height: 844 });
    await phone.addInitScript((l) => localStorage.setItem("admin.locale", l), locale);
    await phone.goto("/settings/domains");
    await expect(phone.getByRole("main")).toContainText(sent);
    await expect(phone.getByRole("main").getByRole("heading", { level: 1 })).toHaveText("Domény");
    expect(await tooWide(phone)).toEqual([]);
    await expectAccessible(phone, `domains-${locale}`);
    await phone.close();
  }
  await page.setViewportSize({ width: 1280, height: 720 });
});

test("removing the last own domain gives the platform's address back", async ({ request }) => {
  await tabTo(page, page.getByRole("button", { name: `More actions: ${HOST}` }));
  await page.keyboard.press("Enter");
  await expect(page.getByRole("menuitem", { name: "Remove" })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(dialog()).toContainText(`The main address will be ${PLATFORM} again.`);
  await tabTo(page, dialog().getByRole("button", { name: "Remove", exact: true }));
  await page.keyboard.press("Enter");
  await expect(dialog()).toBeHidden();
  await expect(row(HOST)).toHaveCount(0);
  await expect(page.getByRole("heading", { name: "Domains by market" })).toBeFocused();
  await expect(row(PLATFORM)).toContainText("Shoppers use this address.");
  await expect
    .poll(
      async () =>
        (await request.get(`http://${PLATFORM}:${port}/`, { maxRedirects: 0 })).headers().location,
      { timeout: 70_000 },
    )
    .toBeUndefined();
  await openPage(page, "Settings", "Team and security", "Activity log");
  await expect(page.getByRole("main")).toContainText("Made this the main web address");
});
