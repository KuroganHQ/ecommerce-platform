/**
 * WP19 acceptance (admin): automated email settings with validation, the dev-only test clock,
 * the run list and a run's detail with cancellation, on the seeded demo shop (`make seed`).
 * Other suites run in parallel on the same shop (the cart and review flows): settings are
 * only changed in ways that keep their schedules, and restored at the end.
 */
import { expect, type Page, test } from "@playwright/test";
import {
  createTenant,
  expectAccessible,
  openPage,
  run,
  signInByMail,
  signInOwner,
  sql,
  switchShop,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

let page: Page;

/** The defaults the parallel cart and review suites rely on. */
function resetDefaults(): void {
  sql(`UPDATE flow_definitions d SET enabled=true, config=CASE d.kind
      WHEN 'abandoned_cart' THEN '{"delays_hours":[1,24,72],"coupon_percent":null}'::jsonb
      WHEN 'review_invite' THEN '{"delays_hours":[168],"coupon_percent":null}'::jsonb
      ELSE config END
    FROM platform.tenants t WHERE t.id=d.tenant_id AND t.slug='demo'`);
}

test.beforeAll(async ({ browser }) => {
  resetDefaults();
  page = await signInOwner(browser);
});

test.afterAll(async () => {
  resetDefaults();
  await page.context().close();
});

const card = (name: string) => page.getByRole("region", { name });
const change = async (name: string) => {
  await card(name)
    .getByRole("button", { name: /^Change/ })
    .click();
  return page.getByRole("dialog", { name });
};

test("flow settings validate, save and persist", async () => {
  await page.goto("/");
  await openPage(page, "Marketing", "Automated emails");
  await expect(page.getByRole("heading", { name: "Automated emails", level: 1 })).toBeVisible();
  for (const name of ["Abandoned cart", "Stock and price alerts", "Review invitation"])
    await expect(card(name)).toBeVisible();
  await expect(card("Abandoned cart")).toContainText("1 hour, 1 day, and 3 days after");
  await expect(card("Review invitation")).toContainText("7 days after delivery");
  await expectAccessible(page, "flows");

  const cart = await change("Abandoned cart");
  await expect(cart.getByLabel("First reminder after", { exact: true })).toHaveValue("1");
  // Decreasing delays are refused before anything is sent.
  const second = cart.getByLabel("Second reminder after", { exact: true });
  await second.fill("0");
  await cart.getByRole("button", { name: "Save", exact: true }).click();
  await expect(cart.getByRole("alert")).toContainText("longer than the one before");
  await second.fill("1");
  // The coupon only touches the last reminder; the first stays at 1 h for the checkout suite.
  // Kobalte checkboxes: the visually hidden input is toggled through its label.
  await cart.locator("label").filter({ hasText: "discount code" }).click();
  await expect(cart.getByRole("checkbox", { name: /discount code/ })).toBeChecked();
  await cart.getByLabel("Discount (%)").fill("15");
  await expectAccessible(page, "flow dialog");
  await cart.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Abandoned cart: settings saved")).toBeVisible();

  const review = await change("Review invitation");
  await review.getByLabel("Ask after delivery in", { exact: true }).fill("150");
  await review.getByLabel(/Hours or days/).selectOption("hours");
  await review.getByRole("button", { name: "Save", exact: true }).click();
  await expect(page.getByText("Review invitation: settings saved")).toBeVisible();

  await page.reload();
  await expect(card("Abandoned cart")).toContainText("15 % code in the last reminder");
  await expect(card("Review invitation")).toContainText("150 hours after delivery");

  // Restore the defaults the other suites rely on.
  const again = await change("Abandoned cart");
  await again.locator("label").filter({ hasText: "discount code" }).click();
  await expect(again.getByLabel("Discount (%)")).toBeHidden();
  await again.getByRole("button", { name: "Save", exact: true }).click();
  await expect(card("Abandoned cart")).toContainText("None");
  const week = await change("Review invitation");
  await week.getByLabel("Ask after delivery in", { exact: true }).fill("7");
  await week.getByLabel(/Hours or days/).selectOption("days");
  await week.getByRole("button", { name: "Save", exact: true }).click();
  await expect(card("Review invitation")).toContainText("7 days after delivery");
  const saved = sql(`SELECT config->>'coupon_percent' IS NULL AND
    config->'delays_hours' = '[1,24,72]'::jsonb AND
    (SELECT config->'delays_hours'->>0 FROM flow_definitions d2
     WHERE d2.tenant_id=d.tenant_id AND d2.kind='review_invite') = '168'
    FROM flow_definitions d JOIN platform.tenants t ON t.id=d.tenant_id
    WHERE t.slug='demo' AND d.kind='abandoned_cart'`);
  expect(saved).toBe("t");
});

test("a switch saves at once and keeps the schedule", async () => {
  await page.goto("/marketing/flows");
  const alerts = card("Stock and price alerts");
  const stored = () =>
    sql(`SELECT enabled || ' ' || config::text FROM flow_definitions d
         JOIN platform.tenants t ON t.id=d.tenant_id WHERE t.slug='demo' AND kind='watchdog'`);
  const before = stored();
  await expect(alerts.getByText("On", { exact: true })).toBeVisible();
  const toggle = alerts.getByRole("switch", { name: "Stock and price alerts" });
  const drawnSwitch = toggle.locator("xpath=following-sibling::div[1]");
  await drawnSwitch.click();
  await expect(page.getByText("Stock and price alerts is off")).toBeVisible();
  await expect(toggle).not.toBeChecked();
  expect(stored()).toBe(before.replace("true", "false"));
  await toggle.press("Space");
  await expect(page.getByText("Stock and price alerts is on")).toBeVisible();
  await expect(toggle).toBeFocused();
  await expect(alerts.getByText("On", { exact: true })).toBeVisible();
  await expect.poll(stored).toBe(before);
});

test("changing the times never switches an automation on, and no press is lost", async () => {
  await page.goto("/marketing/flows");
  const cart = card("Abandoned cart");
  const toggle = cart.getByRole("switch", { name: "Abandoned cart" });
  const enabled = () =>
    sql(`SELECT enabled FROM flow_definitions d JOIN platform.tenants t ON t.id=d.tenant_id
         WHERE t.slug='demo' AND kind='abandoned_cart'`);
  const asked: string[] = [];
  let answer = () => {};
  const held = new Promise<void>((resolve) => {
    answer = resolve;
  });
  await page.route("**/admin/v1/flows/abandoned_cart", async (route) => {
    asked.push(route.request().postData() ?? "");
    if (asked.length === 1) await held;
    await route.continue();
  });
  await expect(toggle).toBeChecked();
  await toggle.press("Space");
  await expect(cart.getByRole("button", { name: /^Change/ })).toBeDisabled();
  await toggle.press("Space");
  await toggle.press("Space");
  answer();
  await expect(cart.getByRole("button", { name: /^Change/ })).toBeEnabled();
  expect(asked.map((body) => JSON.parse(body))).toEqual([
    { enabled: false },
    { enabled: true },
    { enabled: false },
  ]);
  await expect(toggle).not.toBeChecked();
  expect(enabled()).toBe("f");

  const dialog = await change("Abandoned cart");
  await dialog.getByLabel("Third reminder after", { exact: true }).fill("4");
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(cart).toContainText("4 days");
  await expect(toggle).not.toBeChecked();
  expect(enabled()).toBe("f");
  await page.unroute("**/admin/v1/flows/abandoned_cart");
  resetDefaults();
});

test("a press that waits for its turn stays in the shop it was made in", async ({ browser }) => {
  const email = `flows-${run}@example.test`;
  const shops = ["Fifth", "Sixth"].map(
    (name, i) => createTenant(`flows-${i}-${run}`, `${name} ${run}`, email).tenant_id,
  );
  const own = await signInByMail(browser, email);
  await own.goto("/marketing/flows");
  const toggle = own.getByRole("switch", { name: "Abandoned cart" });
  const asked: string[] = [];
  let answer = () => {};
  const held = new Promise<void>((resolve) => {
    answer = resolve;
  });
  await own.route("**/admin/v1/flows/abandoned_cart", async (route) => {
    asked.push(route.request().headers()["x-tenant-id"] ?? "");
    if (asked.length === 1) await held;
    await route.continue();
  });
  await toggle.press("Space");
  await toggle.press("Space");
  await expect.poll(() => asked.length).toBe(1);
  await switchShop(own, "Fifth", "Sixth");
  await openPage(own, "Marketing", "Automated emails");
  await expect(toggle).toBeVisible();
  answer();
  await toggle.press("Space");
  await expect(own.getByRole("button", { name: /^Change.*Abandoned cart/ })).toBeEnabled();
  const [pressedIn] = asked;
  expect(asked).toEqual([pressedIn, shops.find((shop) => shop !== pressedIn)]);
  await own.context().close();
});

test("without the address, the activity still says who it is about", async () => {
  await page.route("**/admin/v1/flows/runs", async (route) => {
    const run = {
      id: "01a2a451-8e10-72bd-97cd-4c4322ec6f91",
      kind: "watchdog",
      source_kind: "watch",
      source_id: "01a2a451-8e10-72bd-97cd-4c4322ec6f91",
      customer_id: null,
      customer_name: null,
      email: null,
      source_at: null,
      status: "completed",
      next_step: 1,
      due_at: "2026-12-01T10:00:00Z",
      exit_reason: "fired",
      attempts: 0,
      last_error: null,
    };
    const named = { customer_id: run.id, customer_name: "Jana Nováková" };
    await route.fulfill({ json: { items: [run, { ...run, ...named }] } });
  });
  await page.goto("/marketing/flows");
  const activity = page.getByRole("region", { name: "Recent activity" });
  await expect(activity.getByRole("link")).toHaveText(["A visitor", "Jana Nováková"]);
  await page.unroute("**/admin/v1/flows/runs");
});

test("the dev test clock moves flow time forward", async () => {
  await page.goto("/marketing/flows");
  const clock = page.getByRole("region", { name: "Test clock" });
  await clock.getByText("Test clock").click();
  const before = await clock.getByTestId("flow-clock-now").textContent();
  await clock.getByLabel("Advance by (hours)").fill("0");
  await clock.getByRole("button", { name: "Advance" }).click();
  await expect(clock.getByText("Enter whole hours from 1 to 2160.")).toBeVisible();
  await clock.getByLabel("Advance by (hours)").fill("1");
  await clock.getByRole("button", { name: "Advance" }).click();
  await expect(page.getByText(/^Flow time is now/)).toBeVisible();
  await expect(clock.getByTestId("flow-clock-now")).not.toHaveText(before ?? "");
});

test("a run shows its details and can be cancelled", async () => {
  // A cart run due 300 days past the shop's (shifted) flow clock: parallel suites advance it
  // by at most days, so the worker never touches it during the test.
  const tenant = sql("SELECT id FROM platform.tenants WHERE slug='demo'");
  const market = sql(`SELECT id FROM markets WHERE tenant_id='${tenant}' AND is_default`);
  const cart = sql(`INSERT INTO carts(tenant_id,market_id,email,locale,currency,last_activity_at)
    VALUES('${tenant}','${market}','flows-admin-${run}@example.test','cs','CZK',now())
    RETURNING id`)
    .split("\n")[0]
    ?.trim();
  const id =
    sql(`INSERT INTO flow_runs(tenant_id,definition_id,source_kind,source_id,due_at,config_snapshot)
    SELECT '${tenant}',id,'cart','${cart}',
      now() + make_interval(secs => COALESCE((SELECT offset_seconds FROM flow_test_clocks
        WHERE tenant_id='${tenant}'), 0)) + interval '300 days',config FROM flow_definitions
    WHERE tenant_id='${tenant}' AND kind='abandoned_cart' RETURNING id`)
      .split("\n")[0]
      ?.trim();

  const who = `flows-admin-${run}@example.test`;
  await page.goto("/marketing/flows");
  await page
    .getByRole("region", { name: "Recent activity" })
    .getByRole("link", { name: who })
    .click();
  await expect(page).toHaveURL(`/marketing/flows/runs/${id}`);
  await expect(page.getByRole("heading", { name: who, level: 1 })).toBeVisible();
  await expect(page.getByText("Abandoned cart", { exact: true })).toBeVisible();
  await expect(page.getByText("In progress", { exact: true })).toBeVisible();
  await expect(page.getByText("Email 1", { exact: true })).toBeVisible();
  await expect(page.getByText(/^Goes out/)).toBeVisible();
  await expect(page.getByText("Left the cart", { exact: true })).toBeVisible();
  await expectAccessible(page, "flow run");

  await page.getByRole("button", { name: "Stop the remaining emails" }).click();
  const dialog = page.getByRole("dialog", { name: "Stop the remaining emails?" });
  await dialog.getByRole("button", { name: "Stop the remaining emails" }).click();
  await expect(page.getByText("No more emails will be sent").first()).toBeVisible();
  await expect(page.getByText("Stopped", { exact: true })).toBeVisible();
  await expect(page.getByText("Stopped by your staff")).toBeVisible();
  await expect(page.getByRole("button", { name: "Stop the remaining emails" })).toBeHidden();
  expect(sql(`SELECT status || ':' || exit_reason FROM flow_runs WHERE id='${id}'`)).toBe(
    "cancelled:manual",
  );
});

test("a run names its emails by subject, says why one failed and opens it", async () => {
  const id = "01a2a451-8e10-72bd-97cd-4c4322ec6f91";
  const step = {
    ...{ step_number: 0, status: "sent", message_id: id, reason: null },
    ...{ email_status: "accepted", subject: "Zapomněli jste košík", email_error: null },
    email_attempts: 1,
    executed_at: "2026-12-01T10:00:00Z",
  };
  const failed = {
    ...{ ...step, step_number: 1, subject: "Košík pořád čeká" },
    ...{ email_status: "failed", email_error: "550 5.1.1 no such user" },
  };
  const trying = {
    ...{ ...step, step_number: 2, subject: "Poslední připomínka", email_attempts: 2 },
    ...{ email_status: "pending", email_error: "451 try again later" },
  };
  const first = {
    ...{ ...step, step_number: 3, subject: "Právě odchází", email_status: "sending" },
  };
  await page.route(`**/admin/v1/flows/runs/${id}`, (route) =>
    route.fulfill({
      json: {
        run: {
          ...{ id, kind: "abandoned_cart", source_kind: "cart", source_id: id },
          ...{ customer_id: null, customer_name: null, email: "eva@example.test" },
          ...{ source_at: null, status: "active", next_step: 4, due_at: "2026-12-30T10:00:00Z" },
          ...{ exit_reason: null, attempts: 0, last_error: null },
        },
        steps: [step, failed, trying, first],
      },
    }),
  );
  await page.goto(`/marketing/flows/runs/${id}`);
  const emails = page.getByRole("region", { name: "Emails" }).getByRole("listitem");
  await expect(emails.first()).toContainText("Zapomněli jste košík");
  await expect(emails.first()).toContainText("Sent");
  await expect(emails.nth(1)).toContainText("Košík pořád čeká");
  await expect(emails.nth(1)).toContainText("Failed");
  await expect(emails.nth(1)).toContainText("Not delivered: ");
  await expect(emails.nth(2)).toContainText("Waiting");
  await expect(emails.nth(2)).toContainText("Tried 2 times, it will be tried again");
  await expect(emails.nth(2)).not.toContainText("Not delivered");
  await expect(emails.nth(3)).toContainText("Právě odchází");
  await expect(emails.nth(3)).not.toContainText("Tried");
  await expect(emails.last()).toContainText("It is still sent, although an earlier one");
  await expectAccessible(page, "the emails of a run");
  const asked = page.waitForRequest(`**/admin/v1/emails/${id}`);
  await emails
    .nth(1)
    .getByRole("button", { name: /^Open the email/ })
    .click();
  await asked;
  await expect(page.getByRole("dialog", { name: "Košík pořád čeká" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.unroute(`**/admin/v1/flows/runs/${id}`);
});
