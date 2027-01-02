import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, signInOwner } from "./support";

test.use({ launchOptions: { ignoreDefaultArgs: ["--hide-scrollbars"] } });

let page: Page;

test.beforeAll(async ({ browser }) => {
  page = await signInOwner(browser);
  await expect(page.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
});

test.afterAll(async () => {
  await page.context().close();
});

const total = () => page.getByRole("main").getByRole("columnheader", { name: "Total" });

async function hiddenPart(): Promise<number> {
  return total().evaluate((cell) => {
    const card = cell.closest("section")?.getBoundingClientRect().right ?? 0;
    return Math.round(cell.getBoundingClientRect().right - card);
  });
}

async function dragAlongBottom(by: number): Promise<void> {
  const list = await page
    .getByRole("main")
    .getByRole("table")
    .locator("xpath=ancestor::section[1]")
    .boundingBox();
  const height = page.viewportSize()?.height ?? 0;
  const from = (list?.x ?? 0) + 60;
  await page.mouse.move(from, height - 6);
  await page.mouse.down();
  await page.mouse.move(from + by, height - 6, { steps: 8 });
  await page.mouse.up();
}

test("a mouse reaches the last column of a long list from the bottom of the window", async () => {
  await page.setViewportSize({ width: 1090, height: 420 });
  await page.goto("/orders");
  await expect(total()).toBeVisible();
  const table = page.getByRole("main").getByRole("table");
  expect((await table.boundingBox())?.height).toBeGreaterThan(420);
  expect(await hiddenPart()).toBeGreaterThan(0);

  await dragAlongBottom(600);
  await expect.poll(hiddenPart).toBeLessThanOrEqual(0);
  await expectAccessible(page, "a list wider than the window");

  await page
    .getByRole("checkbox", { name: /^Select order/ })
    .first()
    .focus();
  await page.keyboard.press("Space");
  await expect(page.getByRole("button", { name: "Print labels" })).toBeVisible();
  expect(await hiddenPart()).toBeGreaterThan(0);
  await dragAlongBottom(600);
  await expect.poll(hiddenPart).toBeLessThanOrEqual(0);
});
