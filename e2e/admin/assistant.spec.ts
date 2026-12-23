import { expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  assistant,
  createTenant,
  expectAccessible,
  magicLink,
  mainMenu,
  newChat,
  openPage,
  run,
  signInOwner,
  useEnglish,
} from "./support.ts";

let page: Page;

test.beforeAll(async ({ browser }) => {
  page = await signInOwner(browser);
  await expect(mainMenu(page)).toBeVisible();
});

test.afterAll(async () => {
  await page.context().close();
});

test.beforeEach(async () => {
  await page.setViewportSize({ width: 1280, height: 860 });
});

const toggle = () => page.getByRole("button", { name: "Assistant", exact: true });
const message = () => assistant(page).getByRole("textbox", { name: "Message" });
const main = () => page.getByRole("main");
const log = (of = page) => assistant(of).getByRole("region", { name: "Conversation" });

async function noSidewaysScroll(): Promise<void> {
  const [content, screen] = await page.evaluate(() => [
    document.documentElement.scrollWidth,
    document.documentElement.clientWidth,
  ]);
  expect(content).toBeLessThanOrEqual(screen ?? 0);
}

test("the conversation, a pending reply and the draft survive moving between pages", async () => {
  await page.goto("/orders");
  const panel = await newChat(page);
  await expect(panel.getByText("Sees: All orders")).toBeVisible();
  await expectAccessible(page, "empty chat");
  await panel.getByRole("button", { name: "Which orders should I ship first?" }).click();
  await expect(panel.getByText("Working on it…").last()).toBeVisible();
  await openPage(page, "Products");
  await expect(panel.getByText("Sees: All products")).toBeVisible();
  await expect(log()).toContainText(/Orders to ship \(\d+\)|No orders are waiting/, {
    timeout: 30_000,
  });
  await expect(panel.getByRole("status")).toContainText(/Orders to ship|No orders/);
  await message().fill("A thought for later");
  await expectAccessible(page, "answer with a link");

  await panel.getByRole("link", { name: "All orders" }).click();
  await expect(main().getByRole("heading", { level: 1, name: "Orders" })).toBeVisible();
  await expect(panel.getByText("Which orders should I ship first?")).toBeVisible();
  await expect(message()).toHaveValue("A thought for later");
  await panel.getByRole("button", { name: "Close assistant" }).click();
  await expect(panel).toHaveCount(0);
  await expect(toggle()).toBeFocused();
  await toggle().click();
  await expect(message()).toHaveValue("A thought for later");

  await page.reload();
  await expect(panel).toHaveCount(0);
  await toggle().click();
  await expect(panel.getByText("Which orders should I ship first?")).toBeVisible();
});

test("recent chats and a new chat", async () => {
  await page.goto("/insights");
  const panel = await newChat(page);
  await message().fill(`What can you do ${run}?`);
  await message().press("Enter");
  await expect(log().getByText("I am the demo assistant.")).toBeVisible({ timeout: 30_000 });
  await panel.getByRole("button", { name: "New chat" }).click();
  await expect(panel.getByText(`What can you do ${run}?`)).toHaveCount(0);
  await panel.getByRole("button", { name: "Recent chats" }).click();
  const recent = panel.getByRole("region", { name: "Recent chats" });
  await expect(recent.getByRole("button").first()).toContainText(`What can you do ${run}?`);
  await expectAccessible(page, "recent chats");
  await recent.getByRole("button").first().click();
  await expect(log().getByText("I am the demo assistant.")).toBeVisible();
  await expect(message()).toBeFocused();
});

test("the old bulk edit address opens the products with the assistant", async () => {
  await page.goto("/ai/bulk-edit");
  await expect(page).toHaveURL("/products");
  await expect(main().getByRole("heading", { level: 1, name: "Products" })).toBeVisible();
  await expect(assistant(page)).toBeVisible();
  await expect(mainMenu(page).getByRole("link", { name: "AI bulk edit" })).toHaveCount(0);
});

test("a design request is carried over to the theme editor", async () => {
  const wish = `Make the header colour darker ${run}`;
  await page.goto("/products");
  const panel = await newChat(page);
  await message().fill(wish);
  await message().press("Enter");
  const link = panel.getByRole("link", { name: "Theme", exact: true });
  await link.click({ timeout: 30_000 });
  await expect(page).toHaveURL("/themes");
  const editor = main().getByRole("textbox", { name: "What should change?" });
  await expect(editor).toHaveValue(wish);

  await editor.fill("");
  await message().fill(`${wish} again`);
  await message().press("Enter");
  await expect(link).toHaveCount(2, { timeout: 30_000 });
  await link.last().click();
  await expect(editor).toHaveValue(`${wish} again`);
});

test("an insight can be asked about", async () => {
  await page.route("**/admin/v1/insights", (route) =>
    route.fulfill({
      headers: { "access-control-allow-origin": "*" },
      json: {
        items: [
          {
            id: "0197a8a0-0000-7000-8000-00000000a158",
            status: "open",
            score: 6,
            detection: { kind: "zero_result_search", query: "batoh", searches: 12 },
            first_detected_on: "2026-12-20",
            last_detected_on: "2026-12-22",
          },
        ],
      },
    }),
  );
  await page.goto("/insights");
  const panel = await newChat(page);
  await main()
    .getByRole("region", { name: "Search for “batoh”" })
    .getByRole("button", { name: "Ask about this" })
    .click();
  await expect(panel.getByText(/what can I do about it\?.*“batoh”.*12 searches/)).toBeVisible();
  await page.unrouteAll();
});

test("a category's assistant buttons close its dialog and keep the category in sight", async () => {
  await page.goto("/categories");
  await newChat(page);
  await main()
    .getByRole("button", { name: /^Actions: / })
    .first()
    .click();
  await page.getByRole("menuitem", { name: "Edit" }).click();
  const dialog = page.getByRole("dialog", { name: "Edit category" });
  const describe = dialog.getByRole("button", { name: "Write with assistant: Description" });
  const name = dialog.getByRole("textbox", { name: "Name (en)" });
  const before = await name.inputValue();
  await name.fill(`${before}x`);
  await expect(describe).toBeDisabled();
  await expect(dialog.getByText("Save your changes first.")).toBeVisible();
  await name.fill(before);
  await expectAccessible(page, "category dialog");
  await describe.click();
  await expect(dialog).toHaveCount(0);
  const panel = assistant(page);
  await expect(panel.getByText("Write the description of this category.")).toBeVisible();
  await expect(panel.getByText(/^Sees: /)).not.toHaveText("Sees: Categories");
});

test("on a phone the chat fills the screen and a followed link closes it", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/products");
  const panel = await newChat(page);
  await expect(panel).toHaveRole("dialog");
  expect(await panel.boundingBox()).toMatchObject({ x: 0, y: 0, width: 390, height: 844 });
  await message().fill("Which orders should I ship?");
  await message().press("Enter");
  const link = panel.getByRole("link", { name: "All orders" });
  await expect(link).toBeVisible({ timeout: 30_000 });
  await noSidewaysScroll();
  await expectAccessible(page, "phone chat");
  await link.click();
  await expect(page).toHaveURL("/orders");
  await expect(panel).toHaveCount(0);
  await expect(main()).toBeFocused();
  await noSidewaysScroll();

  await toggle().click();
  await expect(message()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(panel).toHaveCount(0);
  await expect(toggle()).toBeFocused();
  await toggle().click();
  await page.goBack();
  await expect(page).toHaveURL("/products");
  await expect(panel).toHaveCount(0);

  await main().getByRole("table").getByRole("link").first().click();
  await expect(
    main().getByRole("button", { name: "Write with assistant: Description" }),
  ).toBeVisible();
  await expect(main().getByRole("region", { name: "Prices" }).getByRole("table")).not.toHaveCount(
    0,
  );
  await noSidewaysScroll();
});

test("everything works by keyboard", async () => {
  await page.goto("/orders");
  await toggle().focus();
  await page.keyboard.press("Enter");
  const panel = assistant(page);
  await expect(message()).toBeFocused();
  await panel.getByRole("button", { name: "New chat" }).focus();
  await page.keyboard.press("Enter");
  await expect(message()).toBeFocused();
  await page.keyboard.type("Which orders");
  await page.keyboard.press("Shift+Enter");
  await page.keyboard.type("should I ship?");
  await expect(message()).toHaveValue("Which orders\nshould I ship?");
  await page.keyboard.press("Enter");
  await expect(message()).toHaveValue("");
  const link = panel.getByRole("link", { name: "All orders" });
  await expect(link).toBeVisible({ timeout: 30_000 });
  await page.keyboard.press("Shift+Tab");
  await expect(link).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(panel).toHaveCount(0);
  await expect(toggle()).toBeFocused();
});

test("says when AI is switched off", async () => {
  await page.route("**/admin/v1/ai/usage", async (route) => {
    const response = await route.fetch();
    const body = await response.json();
    return route.fulfill({ response, json: { ...body, provider: "disabled" } });
  });
  await page.goto("/orders");
  await toggle().click();
  await assistant(page).getByRole("button", { name: "New chat" }).click();
  await expect(assistant(page).getByText("The assistant is switched off")).toBeVisible();
  await expect(message()).toHaveCount(0);
  await page.unrouteAll();
});

test("switching the shop or signing out leaves nothing behind", async ({ browser }) => {
  const email = `assistant-${run}@example.test`;
  createTenant(`as-a-${run}`, `First ${run}`, email);
  createTenant(`as-b-${run}`, `Second ${run}`, email);
  const context = await testContext(browser);
  const own = await context.newPage();
  await useEnglish(own);
  await own.goto("/login");
  const since = new Date(Date.now() - 1000);
  await own.getByLabel("Email").fill(email);
  await own.getByRole("button", { name: "Email me a sign-in link" }).click();
  await own.goto(await magicLink(email, since));

  const panel = await newChat(own);
  const box = panel.getByRole("textbox", { name: "Message" });
  await box.fill(`Secret question ${run}`);
  await box.press("Enter");
  await expect(log(own).getByText("I am the demo assistant.")).toBeVisible({ timeout: 30_000 });
  await box.fill("Secret draft");

  const shops = mainMenu(own)
    .locator("xpath=..")
    .getByRole("button", { name: /^Shop: / });
  const other = ((await shops.getAttribute("aria-label")) ?? "").includes("First")
    ? `Second ${run}`
    : `First ${run}`;
  await shops.click();
  await own.getByRole("menuitem", { name: other }).click();
  await expect(shops).toHaveAccessibleName(`Shop: ${other}`);
  await expect(panel).toHaveCount(0);
  await own.getByRole("button", { name: "Assistant", exact: true }).click();
  await expect(panel.getByText("What do you need?")).toBeVisible();
  await expect(box).toHaveValue("");
  await panel.getByRole("button", { name: "Recent chats" }).click();
  await expect(panel.getByText("You have no chats yet.")).toBeVisible();

  await own.getByRole("button", { name: "Account menu" }).click();
  await own.getByRole("menuitem", { name: "Sign out" }).click();
  await expect(own.getByRole("button", { name: "Email me a sign-in link" })).toBeVisible();
  await expect(panel).toHaveCount(0);
  const stored = await own.evaluate(() => JSON.stringify({ ...localStorage, ...sessionStorage }));
  expect(stored).not.toContain("Secret");
  await context.close();
});
