/**
 * WP19 acceptance (admin): automated email settings with validation, the dev-only test clock,
 * the run list and a run's detail with cancellation, on the seeded demo shop (`make seed`).
 * Other suites run in parallel on the same shop (the cart and review flows): settings are
 * only changed in ways that keep their schedules, and restored at the end.
 */
import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, openPage, run, signInOwner, sql } from "./support.ts";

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
  // The input itself is visually hidden: a mouse clicks the drawn switch beside it.
  await toggle.locator("xpath=following-sibling::div[1]").click();
  await expect(page.getByText("Stock and price alerts is off")).toBeVisible();
  await expect(toggle).not.toBeChecked();
  expect(stored()).toBe(before.replace("true", "false"));
  await toggle.press("Space");
  await expect(page.getByText("Stock and price alerts is on")).toBeVisible();
  await expect(toggle).toBeFocused();
  await expect(alerts.getByText("On", { exact: true })).toBeVisible();
  await expect.poll(stored).toBe(before);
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
  await expectAccessible(page, "flow run");

  await page.getByRole("button", { name: "Stop sending" }).click();
  const dialog = page.getByRole("dialog", { name: "Stop sending to this person?" });
  await dialog.getByRole("button", { name: "Stop sending" }).click();
  await expect(page.getByText("No more emails will be sent").first()).toBeVisible();
  await expect(page.getByText("Stopped", { exact: true })).toBeVisible();
  await expect(page.getByText("Stopped by your staff")).toBeVisible();
  await expect(page.getByRole("button", { name: "Stop sending" })).toBeHidden();
  expect(sql(`SELECT status || ':' || exit_reason FROM flow_runs WHERE id='${id}'`)).toBe(
    "cancelled:manual",
  );
});
