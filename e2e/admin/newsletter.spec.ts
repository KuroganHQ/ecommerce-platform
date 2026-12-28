import { readFile } from "node:fs/promises";
/**
 * WP18 acceptance (admin): subscribers, a segment with a live preview, a campaign built from
 * blocks, its sandboxed preview and a test send (checked in Mailpit), the email log,
 * suppressions and the editable email texts, on the seeded demo shop (`make seed`).
 * Nothing is scheduled: the storefront suite running in parallel never receives this campaign,
 * and everything created here is removed again.
 */
import { expect, type Page, test } from "@playwright/test";
import {
  expectAccessible,
  magicLink,
  mailpit,
  openPage,
  rowAction,
  run,
  sql,
  tooWide,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

async function signIn(page: Page, email: string): Promise<void> {
  await useEnglish(page);
  const since = new Date(Date.now() - 1000);
  await page.goto("/login");
  await page.getByLabel("Email").fill(email);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(email, since));
  await expect(page.getByRole("heading", { name: "Home" })).toBeVisible();
}

async function addBlock(page: Page, name: string): Promise<void> {
  await page.getByRole("button", { name: "Add block", exact: true }).click();
  await page.getByRole("menuitem", { name, exact: true }).click();
  // The menu hands focus back to its trigger as it closes; type only after that.
  await expect(page.getByRole("menu")).toBeHidden();
  await expect(page.getByRole("button", { name: "Add block", exact: true })).toBeFocused();
}

/** Subjects of the mail Mailpit holds for `to`. */
async function subjectsFor(to: string): Promise<string[]> {
  const res = await fetch(`${mailpit}/api/v1/search?query=${encodeURIComponent(`to:"${to}"`)}`);
  const body = (await res.json()) as { messages: { Subject: string }[] };
  return body.messages.map((m) => m.Subject);
}

test("staff segment subscribers, build a campaign, preview it and send a test", async ({
  page,
}) => {
  const segment = `Czech ${run}`;
  const campaign = `Autumn ${run}`;
  // Test sends go only to the shop's own staff addresses.
  const tester = "owner@lnen.example";
  await signIn(page, "owner@lnen.example");

  await openPage(page, "Customers", "Subscribers");
  await expect(page.getByRole("heading", { name: "Subscribers", level: 1 })).toBeVisible();
  await expect(page.getByLabel("Search by email")).toBeVisible();
  await expectAccessible(page, "subscribers");
  const reader = `ctenar-${run}@example.test`;
  sql(`INSERT INTO subscribers (tenant_id, email, status, locale, market_id, text_version, source,
         requested_at, confirmed_at)
       SELECT t.id, '${reader}', 'subscribed', 'cs', m.id, 'text-2026-09', 'form',
         '2026-09-01T08:00:00Z', '2026-09-01T09:30:00Z'
       FROM platform.tenants t JOIN markets m ON m.tenant_id = t.id AND m.is_default
       WHERE t.slug = 'demo'`);
  await page.getByLabel("Search by email").fill(reader);
  await rowAction(page, reader, "Consent record");
  const record = page.getByRole("dialog", { name: "Consent record" });
  await expect(record).toContainText("text-2026-09");
  await expect(record).toContainText("LanguageCzechMarketČesko");
  await expect(record.getByText(/Sep 1, 2026, \d+:30/)).toBeVisible();
  await expectAccessible(page, "consent record");
  await record.getByRole("button", { name: "Close" }).click();
  const download = page.waitForEvent("download");
  await page.getByRole("button", { name: "Export 1 row" }).click();
  const file = await download;
  expect(file.suggestedFilename()).toMatch(/^subscribers-\d{4}-\d{2}-\d{2}\.csv$/);
  const csv = await readFile(await file.path(), "utf8");
  expect(csv.split("\r\n")).toHaveLength(3);
  expect(csv).toContain(`${reader};Subscribed;Czech;Česko;No;01.09.2026 10:00:00;`);

  // A segment of Czech-speaking subscribers, previewed before it is saved.
  await openPage(page, "Customers", "Segments");
  await expect(page.getByRole("heading", { name: "Segments", level: 1 })).toBeVisible();
  await page.getByRole("button", { name: "New segment" }).first().click();
  const dialog = page.getByRole("dialog", { name: "New segment" });
  await dialog.getByRole("textbox", { name: "Name", exact: true }).fill(segment);
  await dialog.getByLabel("New condition").selectOption("locale");
  await dialog.getByRole("button", { name: "Add condition" }).click();
  // Kobalte checkboxes: click the label, like a user.
  await dialog.getByText("Czech", { exact: true }).click();
  await expect(dialog.getByRole("checkbox", { name: "Czech" })).toBeChecked();
  await dialog.getByRole("button", { name: "Preview", exact: true }).click();
  await expect(dialog.getByText(/^\d+ (person|people) can get your emails now$/)).toBeVisible();
  await expectAccessible(page, "segment dialog");
  await dialog.getByRole("button", { name: "Create", exact: true }).click();
  await expect(dialog).toBeHidden();
  const listed = page.getByRole("row", { name: new RegExp(segment) });
  await expect(listed).toContainText("Language: Czech");
  const reach =
    sql(`SELECT count(*) FROM subscribers s JOIN platform.tenants t ON t.id = s.tenant_id
    WHERE t.slug = 'demo' AND s.status = 'subscribed' AND s.locale = 'cs'`);
  await expect(listed.getByRole("cell").nth(2)).toHaveText(/^[\d,]+$/);
  expect(Number(await listed.getByRole("cell").nth(2).innerText())).toBeLessThanOrEqual(
    Number(reach),
  );
  await rowAction(page, segment, "Check audience");
  const audience = page.getByRole("dialog", { name: segment });
  await expect(audience.getByText(/^\d+ (person|people) can get your emails now$/)).toBeVisible();
  await expect(audience).toContainText(
    "Blocked addresses and people without consent are left out.",
  );
  await audience.getByRole("button", { name: "Close" }).click();

  // A campaign with a heading, a text and personalized products, sent to the segment.
  await openPage(page, "Marketing", "Campaigns");
  await expect(page.getByRole("heading", { name: "Campaigns", level: 1 })).toBeVisible();
  await page.getByRole("button", { name: "New campaign" }).first().click();
  await expect(page.getByRole("heading", { name: "New campaign", level: 1 })).toBeVisible();
  await page.getByRole("textbox", { name: "Name", exact: true }).fill(campaign);
  await page.getByLabel("Recipients").selectOption({ label: segment });
  await page.getByRole("textbox", { name: "Subject", exact: true }).fill(`Podzimní novinky ${run}`);
  await page.getByRole("textbox", { name: "Heading text", exact: true }).fill("Podzim je tu");
  await page
    .getByRole("textbox", { name: "Body text", exact: true })
    .fill("Vybrali jsme pro vás teplé kousky na chladné dny.");
  await expect(page.getByText("3. Personalized products")).toBeVisible();
  await addBlock(page, "Heading");
  await page.getByRole("button", { name: "Remove: 4", exact: true }).click();
  await page.getByRole("button", { name: "Preview", exact: true }).click();
  const typed = page.frameLocator('iframe[title="Email preview"]');
  await expect(typed.getByText("Podzim je tu").first()).toBeVisible();
  await expect(page.getByText("Still missing", { exact: false })).toHaveCount(0);
  await page.getByRole("textbox", { name: "Heading text", exact: true }).fill("");
  await expect(page.getByText("Still missing: block 1 (Heading).")).toBeVisible();
  await expect(typed.getByText("Podzim je tu")).toHaveCount(0);
  await expect(typed.getByText("Vybrali jsme pro vás teplé kousky").first()).toBeVisible();
  await page.getByRole("textbox", { name: "Heading text", exact: true }).fill("Podzim je tu");
  await page.getByRole("tab", { name: "Slovak" }).click();
  await expect(page.getByText(/^Still missing: subject\./)).toBeVisible();
  await expect(typed.getByText("Podzim je tu")).toHaveCount(0);
  await page.getByRole("tab", { name: "Czech" }).click();
  await expect(typed.getByText("Podzim je tu").first()).toBeVisible();
  await expect(
    page.getByRole("status").filter({ hasText: /can get your emails now/ }),
  ).toContainText(/^\d+ (person|people) can get your emails now/);
  expect(sql(`SELECT count(*) FROM campaigns WHERE name = '${campaign}'`)).toBe("0");
  await expectAccessible(page, "campaign editor", { withoutFrame: "Email preview" });
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByRole("heading", { name: campaign, level: 1 })).toBeVisible();
  await expect(page.getByText("Draft", { exact: true })).toBeVisible();

  // The saved version rendered in a sandboxed frame.
  await page.getByRole("button", { name: "Preview", exact: true }).click();
  const frame = page.locator('iframe[title="Email preview"]');
  await expect(frame).toBeVisible();
  await expect(frame).toHaveAttribute("sandbox", "");
  await expect(
    page.frameLocator('iframe[title="Email preview"]').getByText("Podzim je tu").first(),
  ).toBeVisible();

  await page.getByRole("button", { name: "Send", exact: true }).click();
  const sending = page.getByRole("dialog", { name: "Send the campaign" });
  await expect(sending.getByText(/^Current estimate: \d+ (person|people)$/)).toBeVisible();
  await expectAccessible(page, "send dialog");
  await sending.getByRole("button", { name: "Cancel" }).click();

  await page.getByRole("button", { name: "Send test", exact: true }).click();
  const test_ = page.getByRole("dialog", { name: "Send test" });
  await test_.getByLabel("Email addresses").fill(tester);
  await test_.getByRole("button", { name: "Send", exact: true }).click();
  await expect(test_).toBeHidden();
  await expect(page.getByText("Test emails queued: 1")).toBeVisible();
  await expect
    .poll(() => subjectsFor(tester), { timeout: 30_000 })
    .toContainEqual(`[TEST] Podzimní novinky ${run}`);

  // The email log shows the test message.
  await openPage(page, "Settings", "Emails", "Email history");
  await expect(page.getByRole("heading", { name: "Email history", level: 1 })).toBeVisible();
  await page.getByLabel("Recipient's address").fill(tester);
  const log = page.getByRole("table", { name: "Email history" });
  const row = log.getByRole("row", { name: new RegExp(`Podzimní novinky ${run}`) });
  await expect(row).toContainText(tester);
  await expectAccessible(page, "email log");
  sql(`UPDATE email_messages SET accepted_at = created_at + interval '3 hours'
    WHERE to_email = '${tester}' AND status = 'accepted'`);
  await page.reload();
  await page.getByLabel("Recipient's address").fill(tester);
  await expect(row, "a late email keeps its place in the list").toContainText(/Created .+sent /);
  sql(`UPDATE email_messages SET status = 'failed', accepted_at = NULL,
      updated_at = created_at + interval '5 hours' WHERE to_email = '${tester}'`);
  await page.reload();
  await page.getByLabel("Recipient's address").fill(tester);
  await expect(row, "and so does one that was given up").toContainText(/Created .+failed /);
  const desktop = page.viewportSize() ?? { width: 1280, height: 860 };
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(row).toBeVisible();
  expect(await tooWide(page)).toEqual([]);
  expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(390);
  await page.setViewportSize(desktop);
  await row.getByRole("button", { name: new RegExp(`Podzimní novinky ${run}`) }).click();
  const detail = page.getByRole("dialog");
  await expect(detail.getByText(tester).first()).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(detail).toBeHidden();

  // Clean up: the draft campaign, then its segment.
  await openPage(page, "Marketing", "Campaigns");
  await expect(page.getByRole("row", { name: new RegExp(campaign) })).toContainText("Not sent yet");
  await page.getByLabel("Status").selectOption("cancelled");
  await expect(page.getByRole("row", { name: new RegExp(campaign) })).toHaveCount(0);
  await page.getByLabel("Status").selectOption("draft");
  await rowAction(page, campaign, "Delete");
  await page.getByRole("dialog").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByRole("row", { name: new RegExp(campaign) })).toHaveCount(0);
  await openPage(page, "Customers", "Segments");
  await rowAction(page, segment, "Delete");
  await page.getByRole("dialog").getByRole("button", { name: "Delete", exact: true }).click();
  await expect(page.getByRole("row", { name: new RegExp(segment) })).toHaveCount(0);
});

test("a campaign in Slovak alone can be saved", async ({ page }) => {
  const campaign = `Zľavy ${run}`;
  await signIn(page, "owner@lnen.example");
  await page.goto("/marketing/campaigns/new");
  await page.getByLabel("Name").fill(campaign);
  await page.getByRole("tab", { name: "Slovak" }).click();
  await page.getByRole("textbox", { name: "Subject", exact: true }).fill("Zľavy začínajú");
  await addBlock(page, "Heading");
  await page.getByRole("textbox", { name: "Heading text", exact: true }).fill("Zľavy");
  await page.getByRole("button", { name: "Save draft" }).click();
  await expect(page.getByRole("heading", { name: campaign, level: 1 })).toBeVisible();
  expect(sql(`SELECT jsonb_object_keys(content) FROM campaigns WHERE name = '${campaign}'`)).toBe(
    "sk",
  );
  sql(`DELETE FROM campaigns WHERE name = '${campaign}'`);
});

test("a new campaign names who has no version yet, and its preview is one tap away on a phone", async ({
  page,
}) => {
  await signIn(page, "owner@lnen.example");
  await page.route("**/admin/v1/segments/preview", (route) =>
    route.fulfill({ json: { count: 42, by_locale: { cs: 30, sk: 12 }, sample: [] } }),
  );
  await page.setViewportSize({ width: 390, height: 844 });
  const asked: unknown[] = [];
  page.on("request", (r) => {
    if (r.url().endsWith("/segments/preview")) asked.push(r.postDataJSON());
  });
  let previews = 0;
  await page.route("**/admin/v1/campaigns/preview", async (route) => {
    previews += 1;
    const response = await route.fetch();
    await route.fulfill({ response, json: { ...(await response.json()), shop_locale: "sk" } });
  });
  await page.goto("/marketing/campaigns/new");
  await page.getByRole("textbox", { name: "Subject", exact: true }).fill("Ahoj");
  const reach = page.getByRole("status").filter({ hasText: "can get your emails now" });
  await expect(reach).toContainText("42 people can get your emails now: Czech (30), Slovak (12)");
  await expect(reach).toContainText(
    "No version yet for: Slovak (12). They get the language of their market; if that is missing too, Czech.",
  );
  expect(asked, "asked once the segments are known").toEqual([{}]);
  const preview = page.getByRole("heading", { name: "Preview", exact: true });
  await expect(preview).toHaveCount(0);
  expect(previews, "nothing is rendered before it is asked for").toBe(0);
  await page.getByRole("button", { name: "Preview", exact: true }).click();
  await expect(preview).toBeInViewport();
  await expect(
    page.getByText(/^Still missing: block 1 \(Heading\), block 2 \(Text\)\.$/),
  ).toBeVisible();
  await expect(page.getByText(/^Shop, products and prices of the market /)).toContainText(
    "Products and the footer are in another language: Slovak.",
  );
  expect(await tooWide(page)).toEqual([]);
});

test("subscribers are counted by status, and a phone row opens to language and consent", async ({
  page,
}) => {
  const email = `pocty-${run}@example.test`;
  sql(`INSERT INTO subscribers (tenant_id, email, status, locale, market_id, text_version, source)
    SELECT t.id, '${email}', 'bounced', 'sk', m.id, 'v1', 'form'
    FROM platform.tenants t JOIN markets m ON m.tenant_id = t.id AND m.is_default
    WHERE t.slug = 'demo'`);
  await signIn(page, "owner@lnen.example");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/marketing/subscribers");
  const count = page.getByRole("status").filter({ hasText: /subscribers?/ });
  await expect(count).toContainText(/undeliverable \d+/);
  await page.getByRole("searchbox").fill(email);
  await expect(count).toHaveText("1 subscriber: undeliverable 1");
  await page.getByRole("button", { name: "undeliverable 1" }).click();
  await expect(page.getByRole("button", { name: "Remove filter: Status" })).toBeVisible();
  const row = page.getByRole("row", { name: new RegExp(email) });
  await row.getByText("Language, market and consent").click();
  await expect(row.getByRole("definition").first()).toHaveText("Slovak");
  await expect(row).toContainText("in the shop");
  expect(await tooWide(page)).toEqual([]);
  await expectAccessible(page, "subscribers on a phone");
  sql(`DELETE FROM subscribers WHERE email = '${email}'`);
});

test("a cancelled campaign says so and keeps its times and numbers", async ({ page }) => {
  const campaign = `Zrušená ${run}`;
  const id = sql(`INSERT INTO campaigns (tenant_id, name, content, status, scheduled_at, started_at,
      finished_at, link_key, created_by)
    SELECT id, '${campaign}', '{"cs":{"subject":"Ahoj","blocks":[{"type":"heading","text":"Ahoj"}]}}',
      'cancelled', '2026-11-01T08:00:00Z', '2026-11-01T08:01:00Z', '2026-11-01T08:05:00Z',
      decode(repeat('ab', 32), 'hex'), 'e2e'
    FROM platform.tenants WHERE slug = 'demo' RETURNING id`).split("\n")[0];
  await signIn(page, "owner@lnen.example");
  await page.goto(`/marketing/campaigns/${id}`);
  await expect(page.getByRole("heading", { name: campaign, level: 1 })).toBeVisible();
  const details = page.getByRole("main").locator("dl");
  await expect(details).toContainText(
    /Planned for.*Sending started.*Cancelled.*Recipients processed0Clicks in total0/s,
  );
  await expect(page.getByRole("main").getByText("Sent", { exact: true })).toHaveCount(0);
  await expectAccessible(page, "cancelled campaign", { withoutFrame: "Email preview" });
  sql(`DELETE FROM campaigns WHERE id = '${id}'`);
});

test("a campaign goes out only after the number of people is known, or cannot be", async ({
  page,
}) => {
  const campaign = `Počítaná ${run}`;
  const id = sql(`INSERT INTO campaigns (tenant_id, name, content, link_key, created_by)
    SELECT id, '${campaign}', '{"cs":{"subject":"Ahoj","blocks":[{"type":"heading","text":"Ahoj"}]}}',
      decode(repeat('ab', 32), 'hex'), 'e2e'
    FROM platform.tenants WHERE slug = 'demo' RETURNING id`).split("\n")[0];
  await signIn(page, "owner@lnen.example");
  let counted = () => {};
  const counting = new Promise<void>((resolve) => {
    counted = resolve;
  });
  await page.route("**/admin/v1/segments/preview", async (route) => {
    await counting;
    await route.continue();
  });
  await page.goto(`/marketing/campaigns/${id}`);
  await page.getByRole("button", { name: "Send", exact: true }).click();
  const sending = page.getByRole("dialog", { name: "Send the campaign" });
  const send = sending.getByRole("button", { name: "Send now" });
  await expect(send).toBeDisabled();
  counted();
  await expect(sending.getByText(/^Current estimate: \d+ (person|people)$/)).toBeVisible();
  await expect(send).toBeEnabled();
  await sending.getByRole("button", { name: "Cancel" }).click();

  await page.unroute("**/admin/v1/segments/preview");
  await page.route("**/admin/v1/segments/preview", (route) => route.fulfill({ status: 400 }));
  await page.getByRole("button", { name: "Send", exact: true }).click();
  await expect(sending).toContainText("The number could not be loaded.");
  await expect(send).toBeEnabled();
  sql(`DELETE FROM campaigns WHERE id = '${id}'`);
});

test("on a phone a sent campaign says that its last emails still wait", async ({ page }) => {
  const campaign = `Čekající ${run}`;
  sql(`WITH c AS (INSERT INTO campaigns (tenant_id, name, content, status, scheduled_at, link_key, created_by)
      SELECT id, '${campaign}', '{"cs":{"subject":"Ahoj","blocks":[{"type":"heading","text":"Ahoj"}]}}',
        'sent', now(), decode(repeat('ab', 32), 'hex'), 'e2e'
      FROM platform.tenants WHERE slug = 'demo' RETURNING id, tenant_id),
    s AS (INSERT INTO subscribers (tenant_id, email, status, locale, market_id, text_version, source)
      SELECT c.tenant_id, 'cekajici-${run}@example.test', 'subscribed', 'cs', m.id, 'v1', 'form'
      FROM c JOIN markets m ON m.tenant_id = c.tenant_id AND m.is_default RETURNING id)
    INSERT INTO campaign_sends (tenant_id, campaign_id, subscriber_id, status, token_hash)
    SELECT c.tenant_id, c.id, s.id, 'sent', sha256('${run}') FROM c, s`);
  await signIn(page, "owner@lnen.example");
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/marketing/campaigns");
  const row = page.getByRole("row", { name: new RegExp(campaign) });
  await expect(row).toContainText("0 of 1 handed over, still sending");
  await expect(row).not.toContainText("clicked");
  await page.waitForResponse("**/admin/v1/campaigns");
  sql(`DELETE FROM campaigns WHERE name = '${campaign}'`);
  sql(`DELETE FROM subscribers WHERE email = 'cekajici-${run}@example.test'`);
});

test("subscribers are narrowed down by where they come from and when they agreed", async ({
  page,
}) => {
  const imported = `import-${run}@example.test`;
  sql(`INSERT INTO subscribers (tenant_id, email, status, locale, market_id, text_version, source,
         requested_at, confirmed_at)
       SELECT t.id, '${imported}', 'subscribed', 'cs', m.id, 'imported', 'import',
         '2024-03-05T08:00:00Z', '2024-03-05T09:30:00Z'
       FROM platform.tenants t JOIN markets m ON m.tenant_id = t.id AND m.is_default
       WHERE t.slug = 'demo'`);
  await signIn(page, "owner@lnen.example");
  await page.goto("/marketing/subscribers");
  await page.getByRole("button", { name: "Add filter" }).click();
  const panel = page.getByRole("dialog", { name: "Filter the list" });
  await panel.getByRole("tab", { name: "How they signed up" }).click();
  await panel.getByText("Import", { exact: true }).click();
  await panel.getByRole("tab", { name: "Consent confirmed" }).click();
  await panel.getByLabel("From").fill("2024-03-05");
  await panel.getByLabel("To", { exact: true }).fill("2024-03-05");
  await panel.getByRole("button", { name: "Apply" }).click();
  await panel.getByRole("button", { name: "Done" }).click();
  await expect(page).toHaveURL(/source=import/);
  await expect(page).toHaveURL(/confirmed_to=2024-03-05/);
  const table = page.getByRole("main").getByRole("table");
  await expect(table).toContainText(imported);
  for (const row of await table.locator("tbody tr").all())
    await expect(row).toContainText("Mar 5, 2024");
  sql(`DELETE FROM subscribers WHERE email = '${imported}'`);
});

test("owners block an address and edit an email text", async ({ page }) => {
  const blocked = `blocked-${run}@example.com`;
  await signIn(page, "owner@lnen.example");

  await openPage(page, "Settings", "Emails", "Email history");
  await page.getByRole("tab", { name: "Blocked addresses" }).click();
  await page.getByRole("button", { name: "Block address", exact: true }).click();
  const add = page.getByRole("dialog", { name: "Block address" });
  await add.getByLabel("Address").fill(blocked);
  await add.getByLabel("Note").fill("e2e");
  await add.getByRole("button", { name: "Block", exact: true }).click();
  await expect(add).toBeHidden();
  const table = page.getByRole("table", { name: "Blocked addresses" });
  const row = table.getByRole("row", { name: new RegExp(blocked) });
  await expect(row.getByRole("cell", { name: "Blocked by hand", exact: true })).toBeVisible();
  await expectAccessible(page, "suppressions");
  await row.getByRole("button", { name: new RegExp(`^Unblock.*${blocked}`) }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Unblock", exact: true }).click();
  await expect(table.getByRole("row", { name: new RegExp(blocked) })).toHaveCount(0);

  // A Czech subject for the newsletter confirmation, then back to the platform default.
  await openPage(page, "Settings", "Emails", "Email branding");
  await expect(page.getByRole("heading", { name: "Email branding", level: 1 })).toBeVisible();
  await expectAccessible(page, "email branding");
  const texts = page.getByRole("region", { name: "Email texts" });
  await texts.getByLabel("Email", { exact: true }).selectOption("newsletter_confirm");
  await texts.getByLabel("Language").selectOption("cs");
  const subject = texts.getByRole("textbox", { name: "Subject", exact: true });
  await subject.fill("Potvrďte odběr ");
  await texts.getByRole("button", { name: /^Insert shop name.*Subject$/ }).click();
  await expect(subject).toBeFocused();
  await expect(subject).toHaveValue("Potvrďte odběr {shop}");
  await subject.pressSequentially(` ${run}`);
  await page.getByRole("button", { name: "Save texts" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await page.reload();
  await texts.getByLabel("Email", { exact: true }).selectOption("newsletter_confirm");
  await texts.getByLabel("Language").selectOption("cs");
  await expect(subject).toHaveValue(`Potvrďte odběr {shop} ${run}`);
  await subject.fill("");
  await page.getByRole("button", { name: "Save texts" }).click();
  await expect(page.getByText("Changes saved").last()).toBeVisible();
  await page.reload();
  await texts.getByLabel("Email", { exact: true }).selectOption("newsletter_confirm");
  await texts.getByLabel("Language").selectOption("cs");
  await expect(subject).toHaveValue("");
});
