import { type Browser, expect, type Page, type Route, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  assistant,
  createTenant,
  expectAccessible,
  magicLink,
  mainMenu,
  newChat,
  openPage,
  resetLink,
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

const SENDS = /\/admin\/v1\/ai\/conversations(\/[^/]+\/messages)?$/;

async function holdSend(of: Page, end: (route: Route) => Promise<void>): Promise<() => void> {
  let release = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await of.route(SENDS, async (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    await held;
    return end(route);
  });
  return release;
}

async function failHeldSend(of: Page, release: () => void): Promise<void> {
  const failed = of.waitForEvent("requestfailed", (r) => SENDS.test(r.url()));
  release();
  await failed;
  await of.unrouteAll();
}

async function signInByMail(browser: Browser, email: string): Promise<Page> {
  const own = await (await testContext(browser)).newPage();
  await useEnglish(own);
  await own.goto("/login");
  const since = new Date(Date.now() - 1000);
  await own.getByLabel("Email").fill(email);
  await own.getByRole("button", { name: "Email me a sign-in link" }).click();
  await own.goto(await magicLink(email, since));
  await expect(mainMenu(own)).toBeVisible();
  return own;
}

async function switchShop(of: Page, one: string, another: string): Promise<void> {
  const shops = mainMenu(of)
    .locator("xpath=..")
    .getByRole("button", { name: /^Shop: / });
  const other = ((await shops.getAttribute("aria-label")) ?? "").includes(one)
    ? `${another} ${run}`
    : `${one} ${run}`;
  await shops.click();
  await of.getByRole("menuitem", { name: other }).click();
  await expect(shops).toHaveAccessibleName(`Shop: ${other}`);
}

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
  await expect(message()).toBeFocused();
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
  expect(await page.evaluate(() => JSON.stringify(history.state))).not.toContain(wish);
  await openPage(page, "Orders");
  await expect(page).toHaveURL("/orders");
  await page.goBack();
  await expect(editor).toHaveValue("");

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
  const question = /what can I do about it\?.*“batoh”.*12 searches/;
  await expect(message()).toHaveValue(question);
  await expect(message()).toBeFocused();
  await openPage(page, "Orders");
  await expect(panel.getByText("Sees: Insights")).toBeVisible();
  await message().press("Enter");
  await expect(log().getByText(question)).toBeVisible();
  await expect(panel.getByText("Sees: All orders")).toBeVisible();
  await page.unrouteAll();
});

test("a category's assistant buttons close its dialog and keep the category in sight", async () => {
  await page.goto("/categories");
  await newChat(page);
  const menu = main()
    .getByRole("button", { name: /^Actions: / })
    .first();
  const category = ((await menu.getAttribute("aria-label")) ?? "").replace("Actions: ", "");
  await menu.click();
  await page.getByRole("menuitem", { name: "Edit" }).click();
  const dialog = page.getByRole("dialog", { name: category, exact: true });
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
  await expect(message()).toHaveValue("Write the description of this category.");
  await expect(message()).toBeFocused();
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
  await expect(
    main().getByRole("region", { name: "Price and stock" }).getByRole("table"),
  ).not.toHaveCount(0);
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
  const own = await signInByMail(browser, email);

  const panel = await newChat(own);
  const box = panel.getByRole("textbox", { name: "Message" });
  await box.fill(`Secret question ${run}`);
  await box.press("Enter");
  await expect(log(own).getByText("I am the demo assistant.")).toBeVisible({ timeout: 30_000 });
  await box.fill("Secret draft");

  await switchShop(own, "First", "Second");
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
  await own.context().close();
});

test("a message that fails to send comes back only to the chat and shop it was sent from", async ({
  browser,
}) => {
  const email = `assistant-late-${run}@example.test`;
  createTenant(`as-c-${run}`, `Third ${run}`, email);
  createTenant(`as-d-${run}`, `Fourth ${run}`, email);
  const own = await signInByMail(browser, email);
  const panel = await newChat(own);
  const box = panel.getByRole("textbox", { name: "Message" });
  const abort = (route: Route) => route.abort();

  let release = await holdSend(own, abort);
  await box.fill("Secret question");
  await box.press("Enter");
  await expect(box).toHaveValue("");
  await failHeldSend(own, release);
  await expect(box).toHaveValue("Secret question");

  release = await holdSend(own, abort);
  await box.press("Enter");
  await expect(box).toHaveValue("");
  await switchShop(own, "Third", "Fourth");
  await failHeldSend(own, release);
  await own.getByRole("button", { name: "Assistant", exact: true }).click();
  await expect(panel.getByText("What do you need?")).toBeVisible();
  await expect(box).toHaveValue("");
  await own.context().close();
});

test("a message that fails after signing out is not shown to the next account", async ({
  browser,
}) => {
  const first = `assistant-first-${run}@example.test`;
  const next = `assistant-next-${run}@example.test`;
  const password = `Correct horse ${run} battery`;
  createTenant(`as-e-${run}`, `Fifth ${run}`, first);
  createTenant(`as-f-${run}`, `Sixth ${run}`, next);
  const other = await signInByMail(browser, next);
  await other.goto("/account/security");
  const since = new Date(Date.now() - 1000);
  await other.getByRole("button", { name: "Email me a link to set a password" }).click();
  await other.goto(await resetLink(next, since));
  await other.getByLabel("New password").fill(password);
  await other.getByRole("button", { name: "Save password" }).click();
  await expect(other.getByText("Password saved.")).toBeVisible();
  await other.context().close();

  const own = await signInByMail(browser, first);
  const panel = await newChat(own);
  const box = panel.getByRole("textbox", { name: "Message" });
  const release = await holdSend(own, (route) => route.abort());
  await box.fill("Secret question");
  await box.press("Enter");
  await expect(box).toHaveValue("");
  await own.getByRole("button", { name: "Account menu" }).click();
  await own.getByRole("menuitem", { name: "Sign out" }).click();
  await expect(own.getByRole("button", { name: "Email me a sign-in link" })).toBeVisible();
  await own.getByLabel("Email").fill(next);
  await own.getByLabel("Password").fill(password);
  await own.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(mainMenu(own)).toBeVisible();
  await failHeldSend(own, release);
  await own.getByRole("button", { name: "Assistant", exact: true }).click();
  await expect(panel.getByText("What do you need?")).toBeVisible();
  await expect(box).toHaveValue("");
  await own.context().close();
});

test("a late first answer does not pull the person out of a new chat", async () => {
  await page.goto("/orders");
  const panel = await newChat(page);
  const release = await holdSend(page, (route) => route.continue());
  const question = `What can you do later ${run}?`;
  await message().fill(question);
  await message().press("Enter");
  await expect(log().getByText(question)).toBeVisible();
  await panel.getByRole("button", { name: "New chat" }).click();
  await expect(panel.getByText("What do you need?")).toBeVisible();
  release();
  const recent = panel.getByRole("button", { name: "Recent chats" });
  await recent.click();
  await expect(
    panel.getByRole("region", { name: "Recent chats" }).getByRole("button").first(),
  ).toContainText(question);
  await recent.click();
  await expect(panel.getByText("What do you need?")).toBeVisible();
  await expect(log().getByText(question)).toHaveCount(0);
  await page.unrouteAll();
});
