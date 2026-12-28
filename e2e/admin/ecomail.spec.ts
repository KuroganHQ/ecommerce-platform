import { expect, type Page, test } from "@playwright/test";
import {
  eventually,
  expectAccessible,
  openPage,
  rowAction,
  run,
  signInOwner,
  sql,
  tooWide,
} from "./support.ts";

const MOCKS = `http://mocks.localhost:${process.env.HTTP_PORT ?? "8080"}/ecomail/test`;
const KEY = `ecomail-e2e-${run}`;
const at = (name: string) => `${name}-${run}@example.test`;
const [stays, leavesShop, leavesEcomail, waits, erased] = [
  "stays",
  "leaves-shop",
  "leaves-ecomail",
  "waits",
  "erased",
].map(at) as [string, string, string, string, string];

test.afterAll(() => {
  sql(`DELETE FROM subscribers WHERE email LIKE '%-${run}@example.test'`);
});

const tell = (page: Page, what: string, data: object) =>
  page.request.put(`${MOCKS}/${what}`, { data: { key: KEY, list: 1, ...data } });

async function atEcomail(page: Page, email: string, key = KEY, list = 1) {
  const answer = await page.request.get(`${MOCKS}/contacts`, { params: { key } });
  const contacts = (await answer.json()) as Record<
    string,
    { status: number; custom_fields: Record<string, string> }
  >;
  return contacts[`${list} ${email}`];
}

const forgetEcomail = () => {
  sql("DELETE FROM ecomail_accounts");
  sql("DELETE FROM ecomail_erasures");
};

const inShop = (email: string) => sql(`SELECT status FROM subscribers WHERE email = '${email}'`);

function signUp(email: string, status = "subscribed") {
  sql(`WITH shop AS (
         SELECT t.id AS tenant, m.id AS market FROM platform.tenants t
         JOIN markets m ON m.tenant_id = t.id AND m.is_default WHERE t.slug = 'demo'),
       consent AS (
         INSERT INTO consent_records (tenant_id, subject_type, subject_id, purpose, granted,
             text_version, source)
         SELECT tenant, 'email', '${email}', 'email_marketing', true, 'text-2026-09', 'double_opt_in'
         FROM shop WHERE '${status}' = 'subscribed')
       INSERT INTO subscribers (tenant_id, email, status, locale, market_id, text_version, source,
           requested_at, confirmed_at)
       SELECT tenant, '${email}', '${status}', 'cs', market, 'text-2026-09', 'form',
           now() - interval '1 day', CASE '${status}' WHEN 'subscribed' THEN now() - interval '1 day' END
       FROM shop`);
}

test("newsletter contacts stay in step with a list at Ecomail", async ({ browser }) => {
  test.setTimeout(420_000);
  forgetEcomail();
  for (const email of [stays, leavesShop, leavesEcomail, waits, erased])
    signUp(email, email === waits ? "pending" : "subscribed");
  const page = await signInOwner(browser);
  await openPage(page, "Settings", "Integrations", "Ecomail");
  await expect(page.getByRole("heading", { name: "Ecomail", level: 1 })).toBeVisible();
  await expect(page.getByText("Not connected")).toBeVisible();
  await expectAccessible(page, "ecomail, not connected");

  await page.getByLabel("Ecomail API key").fill(`refused-${run}`);
  await page.getByRole("button", { name: "Save and check" }).click();
  await expect(page.getByText("Ecomail does not accept this key.")).toBeVisible();
  await saveKey(page, KEY);
  await chooseList(page, "Newsletter");
  await expect(page.getByText("Nothing is exchanged yet.")).toBeVisible();
  await switchOn(page);
  await expect(page.locator("body")).not.toContainText(KEY);

  await eventually(() => atEcomail(page, stays), 150_000);
  await eventually(async () => (await atEcomail(page, erased))?.status === 1, 60_000);
  expect((await atEcomail(page, stays))?.custom_fields).toEqual({ LANGUAGE: "cs" });
  expect(await atEcomail(page, waits)).toBeUndefined();

  const address = await page.locator("code").innerText();
  await tell(page, "webhook", { url: address });
  await tell(page, "contacts", { email: leavesEcomail, does: "leaves" });
  await openPage(page, "Customers", "Subscribers");
  await page.getByLabel("Search by email").fill(leavesShop);
  await expect(page.getByText(stays)).toHaveCount(0);
  await rowAction(page, leavesShop, "Unsubscribe");
  await page.getByRole("dialog").getByRole("button", { name: "Unsubscribe" }).click();
  await expect(page.getByText("Unsubscribed").first()).toBeVisible();
  await page.goto("/data/privacy");
  await erase(page, erased);

  await eventually(async () => (await atEcomail(page, leavesShop))?.status === 2, 150_000);
  await eventually(() => inShop(leavesEcomail) === "unsubscribed", 90_000);
  await eventually(async () => (await atEcomail(page, erased)) === undefined, 90_000);
  expect((await atEcomail(page, stays))?.status).toBe(1);
  expect(inShop(stays)).toBe("subscribed");

  await page.goto("/settings/ecomail");
  await expect(page.getByText("Last worked")).toBeVisible();
  await look(page, "ecomail");
  await switchOff(page);
  const dialog = page.getByRole("alertdialog").or(page.getByRole("dialog"));
  await page.getByRole("button", { name: "Disconnect" }).click();
  await dialog.getByRole("button", { name: "Disconnect" }).click();
  await expect(page.getByText("Not connected")).toBeVisible();
  expect(inShop(stays)).toBe("subscribed");
  expect((await atEcomail(page, stays))?.status).toBe(1);
});

test("a departure and a deletion stay with the list and account they belong to", async ({
  browser,
}) => {
  test.setTimeout(600_000);
  const [stay, left, first, second] = ["stay", "left", "first", "second"].map((n) =>
    at(`moves-${n}`),
  ) as [string, string, string, string];
  const [one, two, three] = ["one", "two", "three"].map((n) => `ecomail-${n}-${run}`) as [
    string,
    string,
    string,
  ];
  forgetEcomail();
  for (const email of [stay, left, first, second]) signUp(email);
  const page = await signInOwner(browser);
  await page.goto("/settings/ecomail");
  await saveKey(page, one);
  await chooseList(page, "Newsletter");
  await switchOn(page);
  const everybody = async () => (await atEcomail(page, stay, one)) && atEcomail(page, left, one);
  await eventually(everybody, 150_000);

  await tell(page, "contacts", { key: one, email: left, does: "leaves" });
  await page.getByRole("button", { name: "Check the connection" }).click();
  await chooseList(page, "VIP");
  await eventually(() => atEcomail(page, stay, one, 2), 150_000);
  await eventually(() => atEcomail(page, second, one, 2), 60_000);
  expect(inShop(left)).toBe("unsubscribed");
  expect(await atEcomail(page, left, one, 2)).toBeUndefined();

  await switchOff(page);
  await tell(page, "contacts", { key: two, list: 2, email: first, does: "subscribes" });
  await page.goto("/data/privacy");
  await erase(page, first);
  await page.goto("/settings/ecomail");
  await expect(page.getByText("Erased people waiting to be deleted at Ecomail")).toBeVisible();
  await page.getByRole("button", { name: "Change key" }).click();
  await saveKey(page, two);
  await switchOn(page);
  await eventually(async () => (await atEcomail(page, first, one, 2)) === undefined, 150_000);
  await eventually(() => atEcomail(page, second, two, 2), 60_000);
  expect((await atEcomail(page, first, two, 2))?.status).toBe(1);

  await switchOff(page);
  await tell(page, "contacts", { key: three, list: 2, email: second, does: "subscribes" });
  await page.goto("/data/privacy");
  await erase(page, second);
  await tell(page, "revoked", { key: two });
  await page.goto("/settings/ecomail");
  await page.getByRole("button", { name: "Change key" }).click();
  await saveKey(page, three);
  await switchOn(page);
  const byHand = page.getByText("Delete at Ecomail by hand: 1");
  await eventually(async () => {
    await page.reload();
    await expect(page.getByRole("heading", { name: "Connection" })).toBeVisible();
    return byHand.isVisible();
  }, 150_000);
  expect((await atEcomail(page, second, three, 2))?.status).toBe(1);
  await look(page, "ecomail-by-hand");
  await page.getByRole("button", { name: `Deleted at Ecomail: ${second}` }).click();
  await expect(byHand).toBeHidden();
});

async function saveKey(page: Page, key: string) {
  await page.getByLabel("Ecomail API key").fill(key);
  await page.getByRole("button", { name: "Save and check" }).click();
  await expect(page.getByText("Ecomail accepts the key.")).toBeVisible();
}

async function chooseList(page: Page, label: string) {
  await page.getByLabel("Contact list").selectOption({ label });
  await page.getByRole("button", { name: "Save the list" }).click();
  await expect(page.getByRole("definition").filter({ hasText: label })).toBeVisible();
}

async function switchOn(page: Page) {
  await page.getByRole("button", { name: "Switch on", exact: true }).click();
  await expect(page.getByRole("button", { name: "Switch off", exact: true })).toBeVisible();
}

async function switchOff(page: Page) {
  await page.getByRole("button", { name: "Switch off", exact: true }).click();
  const dialog = page.getByRole("alertdialog").or(page.getByRole("dialog"));
  await dialog.getByRole("button", { name: "Switch off" }).click();
  await expect(page.getByRole("button", { name: "Switch on", exact: true })).toBeVisible();
}

async function look(page: Page, name: string) {
  for (const width of [390, 1440]) {
    await page.setViewportSize({ width, height: 900 });
    expect(await tooWide(page), `${width} px`).toEqual([]);
    await expectAccessible(page, `${name} at ${width} px`);
    if (process.env.ECOMAIL_SHOTS)
      await page.screenshot({
        path: `${process.env.ECOMAIL_SHOTS}/${name}-${width}.png`,
        fullPage: true,
      });
  }
}

async function erase(page: Page, email: string) {
  await page.getByLabel("Person's email", { exact: true }).fill(email);
  await page.getByRole("button", { name: "Erase their data" }).click();
  const dialog = page.getByRole("dialog", { name: "Erase personal data?" });
  await dialog.getByRole("textbox").fill(email);
  await dialog.getByRole("button", { name: "Erase their data" }).click();
  await expect(page.getByText(/^Erased:/)).toBeVisible();
}
