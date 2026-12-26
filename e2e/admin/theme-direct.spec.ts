import { expect, type Page, test } from "@playwright/test";
import { at, id, live, MADE, NOW, openChat, run, type Shop, TENANT, version } from "./mock-chat.ts";
import { expectAccessible, tooWide } from "./support.ts";

const buy = (value: string, more: Record<string, unknown> = {}) => ({
  answer: "changes",
  made_for: NOW,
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
const undo = (page: Page) => chat(page).getByRole("button", { name: "Take it back" });
const full = (page: Page) => chat(page).getByRole("button", { name: /^Let AI edit the theme/ });
const PUBLISH = "POST /themes/direct-changes";
const UNDO = "POST /themes/direct-changes/undo";
const WISH = "POST /themes/ai-wishes";
const RUN = "POST /themes/ai-runs";
const starts = (shop: Shop) => shop.sent.filter((call) => call === RUN).length;
const queued = () => run(1, { status: "queued", revision_id: null, revision_number: null });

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
  expect(shop.sent).toEqual([WISH, PUBLISH]);
  const { answer: _, ...sorted } = shop.answer;
  expect(shop.bodies[PUBLISH]).toEqual(sorted);
  await expect(changes(page).getByRole("listitem").nth(0)).toHaveText(/#2448c9.*#17703e/);

  shop.refuse = { [UNDO]: { status: 409, code: "shop_changed" } };
  await undo(page).click();
  await expect(chat(page).getByRole("alert")).toHaveText(
    /Choose an earlier version in the history/,
  );
  shop.refuse = {};
  await undo(page).click();
  await expect(chat(page).getByText("Taken back.")).toBeVisible();
  expect(shop.bodies[UNDO]).toEqual(MADE);
  await expect(chat(page).getByRole("alert")).toHaveCount(0);
});

for (const goes of ["to another shop", "to another page"] as const) {
  test(`a wish whose maker went ${goes} starts nothing`, async ({ page }) => {
    let sorted = () => {};
    const sorting = new Promise<void>((resolve) => (sorted = resolve));
    const shop = await openChat(page, { slow: { sorting }, next: queued });
    await ask(page, "Something nicer");
    await expect.poll(() => shop.sent).toEqual([WISH]);
    if (goes === "to another shop") {
      await page.getByRole("button", { name: /^Shop: / }).click();
      await page.getByRole("menuitem", { name: "Second" }).click();
    } else await page.getByRole("link", { name: "Home", exact: true }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Home" })).toBeAttached();
    const answered = page.waitForResponse(/ai-wishes/);
    sorted();
    await answered;
    await page.waitForTimeout(300);
    expect(shop.sent, "the full edit never starts").toEqual([WISH]);
    expect(shop.headers[WISH]).toBe(TENANT);
  });
}

test("a shop that changed since is said before the click and after it, with one next step", async ({
  page,
}) => {
  const refuse = { [PUBLISH]: { status: 409, code: "shop_changed" } };
  const shop = await openChat(page, { answer: buy("#17703e"), refuse });
  await ask(page, "Green buy button");
  await expect(put(page)).toBeVisible();
  const look = id("c", 5);
  shop.look = { version: look };
  await put(page).click();
  await expect(chat(page).getByRole("alert")).toHaveText(/^Somebody changed the shop/);
  await expect(put(page)).toHaveCount(0);
  await expectAccessible(page, "a change for an older shop");

  shop.refuse = {};
  shop.answer = buy("#17703e", { made_for: { ...NOW, look } });
  await chat(page).getByRole("button", { name: "Prepare it again" }).click();
  await put(page).click();
  await expect(chat(page).getByText("It is in your shop.").first()).toBeVisible();
  await expect(chat(page).getByRole("article")).toHaveCount(1);
  expect(shop.bodies[WISH]).toEqual({ wish: "Green buy button" });
  expect(shop.bodies[PUBLISH]).toMatchObject({ made_for: { look } });
});

test("a change prepared again keeps the refused follow-up and shows the theme of now", async ({
  page,
}) => {
  const texts = [{ section: "hero", part: "heading", locale: "sk", text: "Leto je tu" }];
  const shop = await openChat(page, {
    answer: buy("#17703e", { texts }),
    versions: [version(12), live()],
  });
  const frame = page.getByRole("region", { name: "Preview" }).locator("iframe");
  await ask(page, "Green buy button, headline „Leto je tu“");
  await expect(shown(page).getByRole("heading")).toHaveText("Leto je tu");
  await expect(frame).toHaveAttribute("src", /preview-1--/);
  const theme = id("a", 12);
  shop.refuse = { [WISH]: { status: 409, code: "shop_changed" } };
  shop.look = { revision_id: theme };
  await ask(page, "and square corners");
  await expect(chat(page).getByRole("alert")).toHaveText(/^Somebody changed the shop/);
  await expect(chat(page).getByText("and square corners"), "it is still there").toBeVisible();
  shop.refuse = {};
  shop.answer = buy("#17703e", { texts, made_for: { ...NOW, theme } });
  await chat(page).getByRole("button", { name: "Prepare it again" }).click();
  await expect(put(page)).toBeVisible();
  expect(shop.bodies[WISH]).toEqual({
    wish: "Green buy button, headline „Leto je tu“\nand square corners",
  });
  await expect(frame).toHaveAttribute("src", /preview-12--/);
});

test("a follow-up that is sorted holds the decision, and a new conversation drops its answer", async ({
  page,
}) => {
  const shop = await openChat(page, { answer: buy("#17703e"), next: queued });
  await ask(page, "Green buy button");
  await expect(put(page)).toBeEnabled();
  let sorted = () => {};
  shop.slow = { sorting: new Promise<void>((resolve) => (sorted = resolve)) };
  shop.answer = { answer: "needs_edit" };
  await ask(page, "and larger photos");
  await expect(put(page)).toBeDisabled();
  await expect(chat(page).getByRole("button", { name: "Discard" })).toBeDisabled();
  await chat(page).getByRole("button", { name: "New conversation" }).click();
  const answered = page.waitForResponse(/ai-wishes/);
  sorted();
  await answered;
  await page.waitForTimeout(300);
  expect(shop.sent, "no full edit starts").toEqual([WISH, WISH]);
  await expect(chat(page).getByRole("article")).toHaveCount(0);
  await expect(chat(page).getByRole("textbox", { name: "Your wish" })).toHaveValue(
    "and larger photos",
  );
});

test("a text is published also when the home page did not load", async ({ page }) => {
  const texts = [{ section: "hero", part: "heading", locale: "sk", text: "Leto je tu" }];
  const refuse = { "GET /home": { status: 409, code: "no_live_theme" } };
  const shop = await openChat(page, { answer: buy("#17703e", { texts }), refuse });
  await ask(page, "x");
  await put(page).click();
  await expect(chat(page).getByText("It is in your shop.").first()).toBeVisible();
  expect(shop.bodies[PUBLISH]).toMatchObject({ texts });
});

const PARAGRAPHS = ["Šijeme v Žiline.", "Druhý odsek.", "Tretí odsek."];
test("the preview shows a section text as it goes live, and today's shop is the live one", async ({
  page,
}) => {
  const said = (text: string) =>
    buy("", { tokens: {}, texts: [{ section: "s-1", part: "text", locale: "sk", text }] });
  const long = `${"Šijeme z ľanu. ".repeat(39).trim()}!`;
  expect(long.length).toBeGreaterThan(500);
  const story = {
    id: "s-1",
    type: "text_picture",
    heading: { sk: "O nás" },
    text: { sk: PARAGRAPHS.join("\n") },
  };
  const draft = { id: id("d", 5), live_changed: false, hero: {}, sections: [] };
  const shop = await openChat(page, {
    answer: said(long),
    home: { sections: [story], draft, revision: { live: NOW.home, draft: draft.id } },
    storefront: `<!doctype html><html lang="sk"><title>Shop</title>
      <main><section><h1>Nové kúsky</h1><p>Demo</p></section>
      <section id="s-1"><div><h2>O nás</h2>${PARAGRAPHS.map((p) => `<p class="lead">${p}</p>`).join("")}
      <a href="/pages/o-nas">Viac</a></div></section></main>
      <script src="/_p/look-preview.js"></script></html>`,
  });
  await ask(page, "x");
  const lead = shown(page).locator("#s-1 p.lead");
  await expect(lead).toHaveText([long]);
  expect(shop.bodies["POST /home/preview"]).toEqual({ locale: "sk", live: true });
  shop.answer = said("Prvý.\n\nDruhý.\nTretí.\nŠtvrtý.");
  await ask(page, "y");
  await expect(lead).toHaveText(["Prvý.", "Druhý.", "Tretí.", "Štvrtý."]);
  await page.getByText("Today's shop", { exact: true }).click();
  await expect(lead).toHaveText(PARAGRAPHS);
  await expect(put(page), "a colleague's draft holds nothing back").toBeVisible();
});

test("an answer without a change leaves what waits and what can be taken back", async ({
  page,
}) => {
  const shop = await openChat(page, { answer: buy("#17703e") });
  await ask(page, "Green buy button");
  await expect(put(page)).toBeVisible();
  shop.answer = { answer: "no_change" };
  await ask(page, "Round corners");
  await expect(chat(page).getByText("Your shop looks like that already")).toBeVisible();
  await expect(shown(page).getByRole("button")).toHaveCSS("background-color", "rgb(23, 112, 62)");
  await put(page).click();
  await expect(undo(page)).toBeVisible();
  await ask(page, "Round corners again");
  await expect(chat(page).getByText("Your shop looks like that already")).toHaveCount(2);
  await undo(page).click();
  await expect(chat(page).getByText("Taken back.")).toBeVisible();
  expect(shop.bodies[UNDO]).toEqual(MADE);
});

test("a colour is shown without loading the page again", async ({ page }) => {
  const shop = await openChat(page, { answer: buy("#17703e") });
  await expect(shown(page).getByRole("button")).toHaveCSS("background-color", "rgb(36, 72, 201)");
  await ask(page, "Green buy button");
  await expect(shown(page).getByRole("button")).toHaveCSS("background-color", "rgb(23, 112, 62)");
  await page.waitForTimeout(300);
  expect(shop.loads).toEqual(["1 /"]);
});

test("a wish that takes the waiting one back leaves nothing to publish", async ({ page }) => {
  const shop = await openChat(page, { answer: buy("#17703e") });
  await ask(page, "Green buy button");
  await expect(put(page)).toBeVisible();
  shop.answer = { answer: "as_today" };
  await ask(page, "blue again");
  await expect(chat(page).getByText("Your shop looks like that today")).toBeVisible();
  await expect(put(page)).toHaveCount(0);
  await expect(shown(page).getByRole("button")).toHaveCSS("background-color", "rgb(36, 72, 201)");
});

test("a change goes to the shop or to AI, never to both", async ({ page }) => {
  let begin = () => {};
  const start = new Promise<void>((resolve) => (begin = resolve));
  const shop = await openChat(page, { answer: buy("#17703e"), slow: { start }, next: queued });
  await ask(page, "Green buy button");
  await full(page).click();
  await expect.poll(() => starts(shop)).toBe(1);
  await expect(put(page)).toBeDisabled();
  await expect(chat(page).getByRole("button", { name: "Discard" })).toBeDisabled();
  await chat(page).getByRole("textbox", { name: "Your wish" }).fill("more");
  await expect(chat(page).getByRole("button", { name: "Send" })).toBeDisabled();
  begin();
  await expect(put(page)).toHaveCount(0);
  expect(shop.sent).toEqual([WISH, RUN]);
});

test("an earlier conversation opens without the change that waits in this one", async ({
  page,
}) => {
  const old = run(1, { created_at: at(-9000), updated_at: at(-9000), status: "discarded" });
  const shop = await openChat(page, {
    answer: buy("#17703e"),
    runs: [old],
    versions: [version(12), live()],
  });
  await ask(page, "Green buy button");
  await expect(put(page)).toBeVisible();
  await chat(page).getByRole("button", { name: "Earlier" }).click();
  await chat(page)
    .getByRole("button", { name: /^Wish 1/ })
    .click();
  await expect(put(page)).toHaveCount(0);
  await expect(changes(page)).toHaveCount(0);
  await ask(page, "Larger photos");
  await expect.poll(() => starts(shop)).toBe(1);
  expect(shop.bodies[RUN]).toEqual({ prompt: "Larger photos", continues_run_id: id("b", 1) });
});

for (const [name, late] of [
  ["a change", buy("#17703e")],
  ["an edit", { answer: "needs_edit" }],
  ["no change", { answer: "no_change" }],
] as const) {
  test(`${name} for a wish of the conversation before does not land in the open one`, async ({
    page,
  }) => {
    const old = run(1, { created_at: at(-9000), updated_at: at(-9000), status: "discarded" });
    let sorted = () => {};
    const shop = await openChat(page, {
      answer: late,
      slow: { sorting: new Promise<void>((resolve) => (sorted = resolve)) },
      runs: [old],
      versions: [version(12), live()],
      next: queued,
    });
    await ask(page, "Green buy button");
    await expect.poll(() => shop.sent).toEqual([WISH]);
    await chat(page).getByRole("button", { name: "Earlier" }).click();
    await chat(page)
      .getByRole("button", { name: /^Wish 1/ })
      .click();
    const box = chat(page).getByRole("textbox", { name: "Your wish" });
    await expect(box, "the wish is still there to read").toHaveValue("Green buy button");
    await expect(chat(page).getByRole("article")).toHaveCount(1);
    await expect(chat(page).getByText("Looking at what this needs.")).toHaveCount(0);
    const answered = page.waitForResponse(/ai-wishes/);
    sorted();
    await answered;
    await page.waitForTimeout(300);
    await expect(chat(page).getByRole("article")).toHaveCount(1);
    await expect(put(page)).toHaveCount(0);
    expect(shop.sent).toEqual([WISH]);
    await ask(page, "Larger photos");
    await expect.poll(() => starts(shop)).toBe(1);
    expect(shop.bodies[RUN]).toEqual({ prompt: "Larger photos", continues_run_id: id("b", 1) });
  });
}

test("the next wish joins the one that waits, and AI can edit the theme for both instead", async ({
  page,
}) => {
  const shop = await openChat(page, {
    answer: buy("#17703e"),
    next: queued,
  });
  await ask(page, "Green buy button");
  await expect(changes(page).getByRole("listitem")).toHaveCount(1);
  const both = { colors: { buy: "#17703e" }, radius: { md: "0" } };
  shop.answer = buy("", { tokens: both });
  await ask(page, "and square corners");
  await expect(changes(page).getByRole("listitem")).toHaveCount(2);
  expect(shop.bodies[WISH]).toEqual({
    wish: "and square corners",
    waiting: { made_for: NOW, tokens: { colors: { buy: "#17703e" } }, texts: [] },
  });
  await full(page).click();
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
    buy("", { tokens: { colors: { background: "#222222" } } }),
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
