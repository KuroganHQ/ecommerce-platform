import { expect, type Page, test } from "@playwright/test";
import { id, openChat, run, TOKENS } from "./mock-chat.ts";
import { expectAccessible, tooWide } from "./support.ts";

const buy = (value: string, more: Record<string, unknown> = {}) => ({
  answer: "changes",
  tokens: { colors: { buy: value } },
  texts: [],
  ...more,
});
const chat = (page: Page) => page.getByRole("region", { name: "Conversation", exact: true });
const ask = async (page: Page, wish: string) => {
  await chat(page).getByRole("textbox", { name: "Your wish" }).fill(wish);
  await chat(page).getByRole("button", { name: "Send" }).click();
};
const changes = (page: Page) => chat(page).getByRole("list", { name: "What changes" });
const shown = (page: Page) =>
  page.getByRole("region", { name: "Preview" }).locator("iframe").contentFrame();
const put = (page: Page) => chat(page).getByRole("button", { name: "Put it in the shop" });

test("a colour and a text are shown first, go to the shop with one click and come back", async ({
  page,
}) => {
  const texts = [{ section: "hero", part: "heading", locale: "sk", text: "Leto je tu" }];
  const shop = await openChat(page, { answer: buy("#17703e", { texts }) });
  await ask(page, "Green buy button, headline „Leto je tu“");
  await expect(changes(page).getByRole("listitem").nth(0)).toHaveText(
    /Buy button.*#2448c9.*#17703e/,
  );
  await expect(changes(page).getByRole("listitem").nth(1)).toHaveText(
    /Main banner, Heading \(Slovak\).*“Nové kúsky”.*“Leto je tu”/,
  );
  await expect(shown(page).getByRole("button")).toHaveCSS("background-color", "rgb(23, 112, 62)");
  await expect(shown(page).getByRole("heading")).toHaveText("Leto je tu");
  await expect(page.getByText("You find the buy button on the page of a product.")).toBeVisible();
  expect(shop.sent).toEqual(["POST /themes/ai-wishes"]);
  await expectAccessible(page, "a change to decide on");

  await page.getByText("Today's shop", { exact: true }).click();
  await expect(shown(page).getByRole("heading")).toHaveText("Nové kúsky");
  await expect(shown(page).getByRole("button")).toHaveCSS("background-color", "rgb(36, 72, 201)");
  await page.getByText("With the change", { exact: true }).click();
  await expect(shown(page).getByRole("heading")).toHaveText("Leto je tu");

  await put(page).click();
  await expect(chat(page).getByText("It is in your shop.").first()).toBeVisible();
  expect(shop.sent).toEqual([
    "POST /themes/ai-wishes",
    "PUT /home/draft",
    "POST /home/publish",
    "POST /themes/look",
  ]);
  expect(shop.bodies["POST /themes/look"]).toEqual({
    revision_id: id("a", 1),
    version: null,
    tokens: { ...TOKENS, colors: { ...TOKENS.colors, buy: "#17703e" } },
  });
  expect(shop.bodies["PUT /home/draft"]).toMatchObject({
    hero: { title: { cs: "Nové kousky", sk: "Leto je tu" } },
    revision: { live: id("d", 1), draft: null },
  });
  await expect(changes(page).getByRole("listitem").nth(0)).toHaveText(/#2448c9.*#17703e/);

  await chat(page).getByRole("button", { name: "Take it back" }).click();
  await expect(chat(page).getByText("Taken back.")).toBeVisible();
  expect(shop.sent.slice(-2)).toEqual([
    `POST /themes/look/versions/${id("c", 1)}/restore`,
    `POST /home/versions/${id("d", 1)}/restore`,
  ]);
});

test("the next wish joins the one that waits, and AI can edit the theme for both instead", async ({
  page,
}) => {
  const shop = await openChat(page, {
    answer: buy("#17703e"),
    next: () => run(1, { status: "queued", revision_id: null, revision_number: null }),
  });
  await ask(page, "Green buy button");
  await expect(changes(page).getByRole("listitem")).toHaveCount(1);
  shop.answer = { answer: "changes", tokens: { radius: { md: "0" } }, texts: [] };
  await ask(page, "and square corners");
  await expect(changes(page).getByRole("listitem")).toHaveCount(2);
  await chat(page)
    .getByRole("button", { name: /^Let AI edit the theme/ })
    .click();
  await expect(chat(page).getByText("AI does it together with the next wish.")).toBeVisible();
  await expect(put(page)).toHaveCount(0);
  expect(shop.bodies["POST /themes/ai-runs"]).toEqual({
    prompt: "Green buy button\nand square corners",
  });
});

test("a wish that needs an edit takes the waiting one with it", async ({ page }) => {
  const shop = await openChat(page, { answer: buy("#17703e") });
  await ask(page, "Green buy button");
  await expect(put(page)).toBeVisible();
  shop.answer = { answer: "needs_edit" };
  shop.next = () => run(1, { status: "running", revision_id: null, revision_number: null });
  await ask(page, "and larger photos");
  await expect(chat(page).getByRole("button", { name: "Stop" })).toBeVisible();
  expect(shop.bodies["POST /themes/ai-runs"]).toEqual({
    prompt: "Green buy button\nand larger photos",
  });
  await expect(put(page)).toHaveCount(0);
});

test("nothing to change is said, and a discarded change is forgotten", async ({ page }) => {
  const shop = await openChat(page, { answer: { answer: "no_change" } });
  await ask(page, "Blue buy button");
  await expect(chat(page).getByText("Your shop looks like that already")).toBeVisible();
  shop.answer = buy("#17703e");
  await ask(page, "Green buy button");
  await chat(page).getByRole("button", { name: "Discard" }).click();
  await expect(chat(page).getByText("Discarded. Nothing in your shop changed.")).toBeVisible();
  await expect(shown(page).getByRole("button")).toHaveCSS("background-color", "rgb(36, 72, 201)");
  expect(shop.sent).toEqual(["POST /themes/ai-wishes", "POST /themes/ai-wishes"]);
});

test("a wish after an edit that waits goes on from that edit", async ({ page }) => {
  const shop = await openChat(page, { answer: buy("#17703e"), runs: [run(1)] });
  await ask(page, "Green buy button");
  await expect.poll(() => shop.sent).toEqual(["POST /themes/ai-runs"]);
  expect(shop.bodies["POST /themes/ai-runs"]).toMatchObject({ continues_run_id: id("b", 1) });
});

for (const [name, answer, more, says, link] of [
  [
    "hard to read",
    { answer: "changes", tokens: { colors: { background: "#222222" } }, texts: [] },
    {},
    /“Text” would be hard to read on “Page background”/,
    undefined,
  ],
  [
    "in a running test",
    buy("#17703e"),
    { look: { theme_test: { id: id("c", 7), name: "Colours", look_test: true } } },
    /after the test Colours ends/,
    "Open the test",
  ],
  [
    "next to an unpublished home page",
    {
      answer: "changes",
      tokens: {},
      texts: [{ section: "hero", part: "heading", locale: "sk", text: "Leto" }],
    },
    { home: { draft: { id: id("d", 5), live_changed: false, hero: {}, sections: [] } } },
    /changes that are not published yet/,
    "Open the home page",
  ],
] as const) {
  test(`a change ${name} says why it waits and offers the next step`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openChat(page, { answer, ...more });
    await ask(page, "x");
    await expect(chat(page).getByRole("alert")).toHaveText(says);
    await expect(put(page)).toHaveCount(0);
    if (link) await expect(chat(page).getByRole("link", { name: link })).toBeVisible();
    await expect(chat(page).getByRole("button", { name: /^Let AI edit/ })).toBeVisible();
    expect(await tooWide(page)).toEqual([]);
    await expectAccessible(page, `a change ${name}`);
  });
}
