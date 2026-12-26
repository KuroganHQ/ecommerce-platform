import { expect, type Page, test } from "@playwright/test";
import { at, id, live, openChat, run, type Shop, version } from "./mock-chat.ts";
import { expectAccessible, tooWide } from "./support.ts";

const NAMES = {
  en: { chat: "Conversation", preview: "Preview", wish: "Your wish", send: "Send" },
  cs: { chat: "Rozhovor", preview: "Náhled", wish: "Vaše přání", send: "Poslat" },
  sk: { chat: "Rozhovor", preview: "Náhľad", wish: "Vaše želanie", send: "Poslať" },
} as const;
type Locale = keyof typeof NAMES;
const LOCALES = Object.keys(NAMES) as Locale[];

const chat = (page: Page, locale: Locale = "en") =>
  page.getByRole("region", { name: NAMES[locale].chat, exact: true });
const stage = (page: Page, locale: Locale = "en") =>
  page.getByRole("region", { name: NAMES[locale].preview, exact: true });
const frame = (page: Page) => page.locator("iframe");
const shown = (page: Page) => frame(page).contentFrame();
const wrote = { tool: "write_file", ok: true, at: at(11.8), detail: "" };
const working = (more: Record<string, unknown> = {}) =>
  run(1, { status: "running", revision_id: null, revision_number: null, ...more });
const building = (n: number, more: Record<string, unknown> = {}) =>
  version(n, { status: "checking", ...more });

function set(shop: Shop, changed: Record<string, unknown>, ...versions: Shop["versions"]) {
  shop.runs = shop.runs.map((r, i) => (i === 0 ? { ...r, ...changed } : r));
  shop.versions = [...versions, live()];
}

test("an empty conversation offers wishes that work, and one goes into the box", async ({
  page,
}) => {
  const shop = await openChat(page);
  const offers = chat(page).getByRole("listitem");
  await expect(offers).toHaveCount(4);
  await expect(shown(page).getByRole("heading")).toHaveText("Nové kúsky");
  await expect(stage(page).getByText("This is what customers see today.")).toBeVisible();
  await expect(stage(page).getByText("Today's shop", { exact: true })).toHaveCount(0);
  await expect(chat(page).getByText(/62\s?% of this month's AI allowance is left\./)).toBeVisible();
  await expectAccessible(page, "an empty conversation");
  await offers.getByRole("button", { name: "Make the corners rounder" }).click();
  const box = chat(page).getByRole("textbox", { name: "Your wish" });
  await expect(box).toHaveValue("Make the corners rounder");
  await expect(box).toBeFocused();
  expect(shop.sent, "nothing is asked before the merchant sends it").toEqual([]);
  shop.next = () => working();
  await page.keyboard.press("Enter");
  await expect(chat(page).getByRole("button", { name: "Stop" })).toBeVisible();
  await expect(box).toHaveValue("");
  expect(shop.sent).toEqual(["POST /themes/ai-wishes", "POST /themes/ai-runs"]);
});

test("the steps say what happens now, and the preview keeps the page through new builds", async ({
  page,
}) => {
  const shop = await openChat(page, { runs: [working()] });
  const now = chat(page).locator("[aria-current=step]");
  await expect(now).toHaveText("Looks at how your shop is built");
  await expect(shown(page).getByRole("heading"), "today's shop until a build exists").toHaveText(
    "Nové kúsky",
  );
  await shown(page).getByRole("link", { name: "Tašky" }).click();
  await expect(shown(page).locator("[data-path]")).toHaveText("/c/bags");

  shop.steps = [wrote];
  await expect(now).toHaveText("Makes the change");
  const first = { revision_id: id("a", 12), revision_number: 12, checks_run: 1 };
  set(shop, first, building(12, { artifact_id: null }));
  await expect(now).toHaveText("Prepares the new version");
  set(shop, first, building(12));
  await expect(now).toHaveText("Checks speed, readability and a purchase");
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
  await expect(shown(page).locator("[data-path]")).toHaveText("/c/bags");
  await expect(stage(page).getByText("Checks still running")).toBeVisible();
  await expect(chat(page).getByRole("button", { name: "Put it in the shop" })).toHaveCount(0);

  const stop = chat(page).getByRole("button", { name: "Stop" });
  await stop.focus();
  shop.steps = [wrote, { ...wrote, tool: "run_checks", ok: false, at: at(12.5) }];
  const second = { revision_id: id("a", 13), revision_number: 13, checks_run: 2 };
  set(shop, second, building(13), building(12, { status: "failed" }));
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 13");
  await expect(shown(page).locator("[data-path]")).toHaveText("/c/bags");
  await expect(stop, "a new build does not take the focus").toBeFocused();
  expect(shop.loads).toEqual(["1 /", "1 /c/bags", "12 /c/bags", "13 /c/bags"]);

  shop.summary = "- The reviews stand above the description, on the product page.\n- Nothing else.";
  set(shop, { ...second, status: "succeeded" }, version(13), building(12, { status: "failed" }));
  await expect(chat(page).getByRole("listitem").getByText("Nothing else.")).toBeVisible();
  await expect(chat(page).getByText(/^Checked on a phone and a computer/)).toBeVisible();
  await expect(chat(page).getByRole("button", { name: "Put it in the shop" })).toBeVisible();
  expect(shop.loads, "the checked version is not loaded again").toHaveLength(4);
  await expectAccessible(page, "a change that waits for the merchant");
});

for (const late of ["versions", "link"] as const) {
  test(`the preview never mixes two builds while the ${late} answer is late`, async ({ page }) => {
    const shop = await openChat(page, {
      runs: [run(1, { status: "running" })],
      versions: [building(12, { status: "failed" }), live()],
      steps: [wrote],
    });
    await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
    let answer = () => {};
    shop.slow = { [late]: new Promise<void>((resolve) => (answer = resolve)) };
    const second = { revision_id: id("a", 13), revision_number: 13, status: "succeeded" };
    set(shop, second, version(13), building(12, { status: "failed" }));
    const put = chat(page).getByRole("button", { name: "Put it in the shop" });
    await expect(chat(page).getByText(/^Checked on a phone/)).toBeVisible();
    await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
    await expect(put, "only for the version on screen").toHaveCount(0);
    answer();
    await expect(shown(page).getByRole("heading")).toHaveText("Verzia 13");
    await expect(put).toBeVisible();
  });
}

test("one confirmed step accepts and publishes, and the version before can come back", async ({
  page,
}) => {
  const shop = await openChat(page, { runs: [run(1)], versions: [version(12), live()] });
  await chat(page).getByRole("button", { name: "Put it in the shop" }).click();
  const question = page.getByRole("dialog");
  await expect(question).toContainText("Put this change in the shop?");
  expect(shop.sent, "nothing before the confirmation").toEqual([]);
  await question.getByRole("button", { name: "Put it in the shop" }).click();
  await expect(chat(page).getByText("It is in your shop.")).toBeVisible();
  expect(shop.sent).toEqual([
    `POST /themes/ai-runs/${id("b", 1)}/accept`,
    `POST /themes/revisions/${id("a", 12)}/publish`,
  ]);
  await expect(stage(page).getByText("This is what customers see today.")).toBeVisible();

  await chat(page).getByRole("button", { name: "Take it back" }).click();
  await question.getByRole("button", { name: "Go back to this version" }).click();
  await expect.poll(() => shop.sent.at(-1)).toBe(`POST /themes/revisions/${id("a", 1)}/publish`);
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
  await expect(chat(page).getByRole("button", { name: "Put it in the shop" })).toHaveCount(0);
});

test("a refused publication keeps the accepted change one click away", async ({ page }) => {
  const publish = `POST /themes/revisions/${id("a", 12)}/publish`;
  const shop = await openChat(page, {
    runs: [run(1)],
    versions: [version(12), live()],
    refuse: { [publish]: { status: 403, code: "fresh_login_required" } },
  });
  const put = chat(page).getByRole("button", { name: "Put it in the shop" });
  const confirm = page.getByRole("dialog").getByRole("button", { name: "Put it in the shop" });
  await put.click();
  await confirm.click();
  await expect(chat(page).getByRole("alert").first()).toBeVisible();
  shop.refuse = {};
  shop.sent.length = 0;
  await put.click();
  await confirm.click();
  await expect(chat(page).getByText("It is in your shop.")).toBeVisible();
  expect(shop.sent, "it is not accepted twice").toEqual([publish]);
});

test("before and after show the same page", async ({ page }) => {
  const shop = await openChat(page, { runs: [run(1)], versions: [version(12), live()] });
  await shown(page).getByRole("link", { name: "Tašky" }).click();
  await expect(shown(page).locator("[data-path]")).toHaveText("/c/bags");
  await stage(page).getByText("Today's shop", { exact: true }).click();
  await expect(shown(page).getByRole("heading")).toHaveText("Nové kúsky");
  await expect(shown(page).locator("[data-path]")).toHaveText("/c/bags");
  await expect(stage(page).getByText("This is what customers see today.")).toBeVisible();
  await stage(page).getByText("With the change", { exact: true }).click();
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
  expect(shop.loads).toEqual(["12 /", "12 /c/bags", "1 /c/bags", "12 /c/bags"]);
});

test("phone and computer switch by keyboard without loading the page again", async ({ page }) => {
  const shop = await openChat(page, { runs: [run(1)], versions: [version(12), live()] });
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
  const width = () => frame(page).evaluate((el) => (el as HTMLElement).offsetWidth);
  await expect.poll(width).toBe(1280);
  await stage(page).getByRole("radio", { name: "Computer" }).focus();
  await page.keyboard.press("ArrowLeft");
  await expect(stage(page).getByRole("radio", { name: "Phone" })).toBeChecked();
  await expect.poll(width).toBe(390);
  expect(shop.loads).toEqual(["12 /"]);
});

const chained = (): Partial<Shop> => ({
  runs: [
    run(3, { continues_run_id: id("b", 1), pictures: [{ id: id("c", 9), name: "shop.png" }] }),
    run(2),
    run(1),
  ],
  versions: [version(14), version(13), version(12), live()],
});

test("an earlier wish is shown again, and the next one goes on from it with pictures", async ({
  page,
}) => {
  const shop = await openChat(page, chained());
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 14");
  const third = chat(page).getByRole("article", { name: "Wish 3" });
  await expect(third.getByText("Goes on from wish 1 · Pictures: shop.png")).toBeVisible();
  await expect(third.getByText(/^You see this version/)).toBeVisible();
  const box = chat(page).getByRole("textbox", { name: "Your wish" });
  await box.fill("Make it blue");
  await chat(page)
    .getByRole("article", { name: "Wish 1" })
    .getByRole("button", { name: "Show this version" })
    .click();
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
  await expect(box, "a half-written wish stays").toHaveValue("Make it blue");
  await expect(chat(page).getByRole("button", { name: "Put it in the shop" })).toBeVisible();
  const file = chat(page).getByLabel("Pictures (up to 3)");
  await file.setInputFiles({
    name: "a.pdf",
    mimeType: "application/pdf",
    buffer: Buffer.from("x"),
  });
  await expect(chat(page).getByRole("alert").first()).toHaveText(
    "Only JPEG, PNG, WebP and GIF images are supported.",
  );
  for (const name of ["a.png", "b.png", "c.png"])
    await file.setInputFiles({ name, mimeType: "image/png", buffer: Buffer.from("x") });
  await expect(file, "no fourth picture").toHaveCount(0);
  await chat(page).getByRole("button", { name: "Remove a.png" }).click();
  await chat(page).getByRole("button", { name: "Send" }).click();
  await expect.poll(() => shop.sent.at(-1)).toBe("POST /themes/ai-runs");
  expect(shop.sent, "pictures always need an edit").not.toContain("POST /themes/ai-wishes");
  expect(shop.bodies["POST /themes/ai-runs"]).toMatchObject({
    prompt: "Make it blue",
    continues_run_id: id("b", 1),
    pictures: [{ name: "b.png" }, { name: "c.png" }],
  });
});

test("a discarded change goes, and the next wish goes on from the one before", async ({ page }) => {
  const shop = await openChat(page, {
    runs: [run(2), run(1)],
    versions: [version(13), version(12), live()],
  });
  await chat(page).getByRole("button", { name: "Discard" }).click();
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
  await expect(
    chat(page)
      .getByRole("article", { name: "Wish 2" })
      .getByText(/^Discarded/),
  ).toBeVisible();
  await chat(page).getByRole("textbox", { name: "Your wish" }).fill("Something else");
  await page.keyboard.press("Enter");
  await expect
    .poll(() => shop.bodies["POST /themes/ai-runs"])
    .toMatchObject({ continues_run_id: id("b", 1) });
});

test("a new conversation starts from today's shop, and earlier ones stay", async ({ page }) => {
  await openChat(page, { runs: [run(1)], versions: [version(12), live()] });
  await chat(page).getByRole("button", { name: "New conversation" }).click();
  await expect(chat(page).getByText("What should change in your shop?")).toBeVisible();
  await expect(shown(page).getByRole("heading")).toHaveText("Nové kúsky");
  await chat(page).getByRole("button", { name: "Earlier" }).click();
  await expectAccessible(page, "earlier conversations");
  await chat(page)
    .getByRole("button", { name: /^Wish 1/ })
    .click();
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
});

for (const [error, says, next] of [
  ["repair_limit: axe", /did not pass the checks/, "Let AI repair it"],
  ["ai_unavailable: 529", /did not finish this time/, "Try again"],
  ["turn_limit: 25", /too much for one change/, "Edit the wish"],
  ["ai_refused: no", /Try to say it differently/, "Edit the wish"],
] as const) {
  test(`a problem is one sentence and one step: ${error}`, async ({ page }) => {
    const shop = await openChat(page, {
      runs: [run(1, { status: "failed", error })],
      versions: [version(12, { status: "failed" }), live()],
    });
    const problem = chat(page).getByRole("alert");
    await expect(problem).toHaveText(new RegExp(`${says.source}.*${next}$`));
    await expect(stage(page).getByText("Did not pass the checks")).toBeVisible();
    await expect(chat(page).getByText(error), "the reason is one click away").toBeHidden();
    await chat(page).getByText("Show the steps and the code", { exact: true }).click();
    await expect(chat(page).getByText(error)).toBeVisible();
    await expect(chat(page).getByRole("region", { name: "Changes in the code" })).toBeVisible();
    await problem.getByRole("button", { name: next }).click();
    if (next === "Edit the wish") {
      await expect(chat(page).getByRole("textbox", { name: "Your wish" })).toHaveValue("Wish 1");
      return;
    }
    await expect
      .poll(() => shop.bodies["POST /themes/ai-runs"])
      .toEqual({
        prompt: next === "Try again" ? "Wish 1" : "Repair what did not pass the checks.",
        continues_run_id: id("b", 1),
      });
  });
}

const failed = (n: number, error: string, more: Record<string, unknown> = {}) =>
  run(n, { status: "failed", error, ...more });

for (const [error, button, sends] of [
  ["repair_limit: axe", "Let AI repair it", { prompt: "Repair what did not pass the checks." }],
  [
    "ai_unavailable: 529",
    "Try again",
    { prompt: "Wish 1", pictures: [{ id: id("c", 9), name: "shop.png" }] },
  ],
] as const) {
  test(`the step under an earlier wish is for that wish: ${button}`, async ({ page }) => {
    const pictures = [{ id: id("c", 9), name: "shop.png" }];
    const shop = await openChat(page, {
      runs: [run(2), failed(1, error, { pictures })],
      versions: [version(13), version(12, { status: "failed" }), live()],
    });
    await expect(shown(page).getByRole("heading")).toHaveText("Verzia 13");
    const box = chat(page).getByRole("textbox", { name: "Your wish" });
    await box.fill("Half a wish");
    await chat(page)
      .getByRole("article", { name: "Wish 1" })
      .getByRole("button", { name: button })
      .click();
    await expect
      .poll(() => shop.bodies["POST /themes/ai-runs"])
      .toEqual({ ...sends, continues_run_id: id("b", 1) });
    await expect(box, "a half-written wish stays").toHaveValue("Half a wish");
  });
}

test("a picture that expired is asked for again", async ({ page }) => {
  const pictures = [{ id: id("c", 9), name: "shop.png" }];
  await openChat(page, {
    runs: [failed(1, "ai_unavailable: 529", { pictures })],
    versions: [version(12), live()],
    refuse: { "POST /themes/ai-runs": { status: 422, code: "ai_picture_missing" } },
  });
  await chat(page).getByRole("button", { name: "Try again" }).click();
  await expect(chat(page).getByRole("alert").last()).toHaveText(/no longer stored/);
  await expect(chat(page).getByRole("textbox", { name: "Your wish" })).toHaveValue("Wish 1");
  await expect(chat(page).getByRole("button", { name: "Remove shop.png" })).toBeVisible();
});

test("a wish that was refused after another conversation opened is back in the box", async ({
  page,
}) => {
  let answer = () => {};
  const old = run(9, { chain_id: id("b", 9), continues_run_id: null });
  await openChat(page, {
    runs: [run(1), { ...old, created_at: at(-900) }],
    versions: [version(12), live()],
    refuse: { "POST /themes/ai-runs": { status: 422, code: "ai_picture_missing" } },
    slow: { start: new Promise<void>((resolve) => (answer = resolve)) },
  });
  const wish = chat(page).getByRole("textbox", { name: "Your wish" });
  await wish.fill("Larger photos");
  await chat(page).getByRole("button", { name: "Send" }).click();
  await expect(wish).toHaveValue("");
  await chat(page).getByRole("button", { name: "Earlier" }).click();
  await chat(page)
    .getByRole("button", { name: /^Wish 9/ })
    .click();
  answer();
  await expect(wish).toHaveValue("Larger photos");
  await expect(chat(page).getByRole("alert").last()).toHaveText(/no longer stored/);
  await expect(chat(page).getByRole("article", { name: "Wish 9" })).toBeVisible();
});

test("a wish that was refused late does not take the place of a picture added since", async ({
  page,
}) => {
  let answer = () => {};
  await openChat(page, {
    runs: [run(1)],
    versions: [version(12), live()],
    refuse: { "POST /themes/ai-runs": { status: 422, code: "ai_picture_missing" } },
    slow: { start: new Promise<void>((resolve) => (answer = resolve)) },
  });
  await chat(page).getByRole("textbox", { name: "Your wish" }).fill("Larger photos");
  await chat(page).getByRole("button", { name: "Send" }).click();
  await chat(page).getByRole("button", { name: "New conversation" }).click();
  const picture = { name: "new.png", mimeType: "image/png", buffer: Buffer.from("x") };
  await chat(page).getByLabel("Pictures (up to 3)").setInputFiles(picture);
  await expect(chat(page).getByRole("button", { name: "Remove new.png" })).toBeVisible();
  const answered = page.waitForResponse(/\/ai-runs$/);
  answer();
  await answered;
  await page.waitForTimeout(300);
  await expect(chat(page).getByRole("button", { name: "Remove new.png" })).toBeVisible();
  await expect(chat(page).getByRole("textbox", { name: "Your wish" })).toHaveValue("");
});

test("a wish after a published edit starts from the live shop without its insight", async ({
  page,
}) => {
  const shop = await openChat(page, {
    runs: [run(1, { insight_id: id("c", 3) })],
    versions: [version(12), live()],
  });
  await chat(page).getByRole("button", { name: "Put it in the shop" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Put it in the shop" }).click();
  await expect(chat(page).getByRole("button", { name: "Take it back" })).toBeVisible();
  shop.next = () =>
    run(2, {
      status: "running",
      chain_id: id("b", 2),
      continues_run_id: null,
      revision_id: null,
      revision_number: null,
    });
  await chat(page).getByRole("textbox", { name: "Your wish" }).fill("Larger photos");
  await page.keyboard.press("Enter");
  await expect(chat(page).getByRole("button", { name: "Stop" })).toBeVisible();
  expect(shop.bodies["POST /themes/ai-runs"]).toEqual({ prompt: "Larger photos" });
  await expect(chat(page).getByRole("article"), "what was said stays").toHaveCount(2);
});

test("a wish right after publishing waits until the shop is known again", async ({ page }) => {
  const shop = await openChat(page, {
    runs: [run(1, { insight_id: id("c", 3) })],
    versions: [version(12), live()],
  });
  await chat(page).getByRole("button", { name: "Put it in the shop" }).click();
  const question = page.getByRole("dialog");
  let answer = () => {};
  shop.slow = { versions: new Promise<void>((resolve) => (answer = resolve)) };
  await question.getByRole("button", { name: "Put it in the shop" }).click();
  await expect.poll(() => shop.sent).toHaveLength(2);
  await page.waitForTimeout(300);
  await page.keyboard.press("Escape");
  const wish = async () => {
    await chat(page).getByRole("textbox", { name: "Your wish" }).fill("Larger photos");
    await chat(page).getByRole("button", { name: "Send" }).click();
  };
  const later = async () => {
    await page.waitForTimeout(1000);
    answer();
  };
  await Promise.all([wish(), later()]);
  await expect.poll(() => shop.bodies["POST /themes/ai-runs"]).toEqual({ prompt: "Larger photos" });
});

test("a retry with a new picture goes on from its own wish, not from the newest", async ({
  page,
}) => {
  const start = "POST /themes/ai-runs";
  const pictures = [{ id: id("c", 9), name: "shop.png" }];
  const shop = await openChat(page, {
    runs: [run(2), failed(1, "ai_unavailable: 529", { pictures })],
    versions: [version(13), version(12, { status: "failed" }), live()],
    refuse: { [start]: { status: 422, code: "ai_picture_missing" } },
  });
  await chat(page)
    .getByRole("article", { name: "Wish 1" })
    .getByRole("button", { name: "Try again" })
    .click();
  await expect(chat(page).getByRole("alert").last()).toHaveText(/no longer stored/);
  shop.refuse = {};
  await chat(page).getByRole("button", { name: "Remove shop.png" }).click();
  const picture = { name: "new.png", mimeType: "image/png", buffer: Buffer.from("x") };
  await chat(page).getByLabel("Pictures (up to 3)").setInputFiles(picture);
  await expect(chat(page).getByText("Goes on from wish 1")).toBeVisible();
  shop.bodies = {};
  await chat(page).getByRole("button", { name: "Send" }).click();
  await expect
    .poll(() => shop.bodies[start])
    .toMatchObject({
      prompt: "Wish 1",
      continues_run_id: id("b", 1),
      pictures: [{ name: "new.png" }],
    });
});

test("a discard that ends late does not leave the conversation opened since", async ({ page }) => {
  let done = () => {};
  const old = run(9, { chain_id: id("b", 9), continues_run_id: null, revision_id: id("a", 14) });
  await openChat(page, {
    runs: [run(1), { ...old, created_at: at(-900) }],
    versions: [version(14), version(12), live()],
    slow: { discard: new Promise<void>((resolve) => (done = resolve)) },
  });
  await chat(page).getByRole("button", { name: "Discard" }).click();
  await chat(page).getByRole("button", { name: "Earlier" }).click();
  await chat(page)
    .getByRole("button", { name: /^Wish 9/ })
    .click();
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 14");
  const answered = page.waitForResponse(/\/discard$/);
  done();
  await answered;
  await page.waitForTimeout(300);
  await expect(chat(page).getByRole("article", { name: "Wish 9" })).toBeVisible();
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 14");
});

test("a new conversation leads to the edit that still runs", async ({ page }) => {
  await openChat(page, { runs: [working()] });
  await chat(page).getByRole("button", { name: "New conversation" }).click();
  await expect(chat(page).getByRole("button", { name: "Stop" })).toHaveCount(0);
  await chat(page).getByRole("button", { name: "Show what AI is working on" }).click();
  await expect(chat(page).getByRole("button", { name: "Stop" })).toBeVisible();
});

test("the allowance is counted again when an edit ends", async ({ page }) => {
  const shop = await openChat(page, { runs: [working()], steps: [wrote] });
  await expect(chat(page).getByText(/62\s?% of this month/)).toBeVisible();
  shop.used = 1_000_000;
  set(shop, { status: "succeeded", revision_id: id("a", 12) }, version(12));
  await expect(chat(page).getByText(/50\s?% of this month/)).toBeVisible();
});

const PAGES = [{ path: "/p/x", kind: "product", lcp_ms: 1720, missed_lcp_target_ms: 1500 }];
const slowReport = (failures: string[]) => ({
  failures,
  steps: [{ name: "budget", status: failures.length ? "failed" : "passed", pages: PAGES }],
});
for (const [status, says] of [
  ["succeeded", /^Checked on a phone and a computer: readable, and a purchase works\.$/],
  ["failed", /did not pass the checks/],
] as const) {
  test(`a slow page is named and never called fast: ${status}`, async ({ page }) => {
    const report = slowReport(status === "failed" ? ["product: TBT 900 ms"] : []);
    const error = status === "failed" ? "repair_limit: tbt" : null;
    await openChat(page, {
      runs: [run(1, { status, error })],
      versions: [version(12, { status: status === "failed" ? "failed" : "ready" }), live()],
      report,
    });
    await expect(chat(page).getByText(says)).toBeVisible();
    await expect(chat(page).getByText(SLOW.en)).toBeVisible();
    await expect(chat(page).getByText(/\bfast\b/)).toHaveCount(0);
  });
}

test("on a phone the preview keeps its page, and a refused publication is said there", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  const publish = `POST /themes/revisions/${id("a", 12)}/publish`;
  const shop = await openChat(page, {
    runs: [run(1)],
    versions: [version(12), live()],
    refuse: { [publish]: { status: 403, code: "fresh_login_required" } },
  });
  const tab = (name: string) => page.getByText(name, { exact: true }).first().click();
  await tab("Preview");
  await shown(page).getByRole("link", { name: "Tašky" }).click();
  await expect(shown(page).locator("[data-path]")).toHaveText("/c/bags");
  await tab("Conversation");
  await expect(stage(page)).toBeHidden();
  await tab("Preview");
  await expect(shown(page).locator("[data-path]")).toHaveText("/c/bags");
  expect(shop.loads, "it was not loaded again").toEqual(["12 /", "12 /c/bags"]);

  await stage(page).getByRole("button", { name: "Put it in the shop" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Put it in the shop" }).click();
  await expect(stage(page).getByRole("alert").first()).toBeInViewport();
  await expectAccessible(page, "a refused publication on a phone");
});

test("a stopped change stays out of the shop", async ({ page }) => {
  await openChat(page, {
    runs: [run(1, { status: "running" })],
    versions: [building(12), live()],
    steps: [wrote],
  });
  await chat(page).getByRole("button", { name: "Stop" }).click();
  await expect(chat(page).getByText("Stopped. Nothing in your shop changed.")).toBeVisible();
  await expect(chat(page).getByRole("button", { name: "Put it in the shop" })).toHaveCount(0);
});

test("staff who are no admins read the conversation and change nothing", async ({ page }) => {
  await openChat(page, { runs: [run(1)], versions: [version(12), live()], role: "staff" });
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
  await expect(chat(page).getByRole("textbox")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Put it in the shop" })).toHaveCount(0);
});

const SLOW = {
  en: "1.72 s, the target is 1.5 s",
  cs: "1,72 s, cíl je 1,5 s",
  sk: "1,72 s, cieľ je 1,5 s",
};
const PUT = { en: "Put it in the shop", cs: "Dát do obchodu", sk: "Dať do obchodu" };

for (const locale of LOCALES) {
  test(`on a phone the preview is one tap away (${locale})`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await openChat(
      page,
      { ...chained(), report: slowReport([]), summary: "- One.\n- Two." },
      { locale },
    );
    const names = NAMES[locale];
    await expect(chat(page, locale).getByText(SLOW[locale]).first()).toBeVisible();
    await expect(chat(page, locale).getByRole("button", { name: PUT[locale] })).toBeInViewport();
    await expect(stage(page, locale)).toBeHidden();
    expect(await tooWide(page)).toEqual([]);
    await expectAccessible(page, `the conversation on a phone, ${locale}`);

    await page.getByText(names.preview, { exact: true }).first().click();
    await expect(chat(page, locale)).toBeHidden();
    await expect(shown(page).getByRole("heading")).toHaveText("Verzia 14");
    await expect(stage(page, locale).getByRole("button", { name: PUT[locale] })).toBeInViewport();
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth),
    ).toBeLessThanOrEqual(0);
    await expectAccessible(page, `the preview on a phone, ${locale}`);
  });
}

for (const locale of LOCALES) {
  test(`a wish that needs no change is told with its reason (${locale})`, async ({ page }) => {
    const summary = "The free shipping bar is already on every page.";
    const none = { status: "unchanged", revision_id: null, revision_number: null };
    await openChat(page, { runs: [run(1, none)], summary }, { locale });
    await expect(chat(page, locale).getByText(summary)).toBeVisible();
    await expect(chat(page, locale).getByRole("alert")).toHaveCount(0);
    await expect(chat(page, locale).getByRole("button", { name: PUT[locale] })).toHaveCount(0);
    await expect(shown(page).getByRole("heading")).toHaveText("Nové kúsky");
    await expectAccessible(page, `nothing to change, ${locale}`);
  });
}

test("a wish without a version of its own shows the one it started from", async ({ page }) => {
  const none = { status: "unchanged", revision_id: null, revision_number: null };
  const shop = await openChat(page, {
    runs: [run(3, none), run(2, { status: "discarded" }), run(1)],
    versions: [version(13), version(12), live()],
  });
  await expect(shown(page).getByRole("heading")).toHaveText("Verzia 13");
  await expect(
    stage(page).getByText("You see the one from step 2, where it started."),
  ).toBeVisible();
  await expect(chat(page).getByRole("button", { name: "Put it in the shop" })).toHaveCount(0);
  await chat(page).getByRole("textbox", { name: "Your wish" }).fill("Go on");
  await page.keyboard.press("Enter");
  await expect
    .poll(() => shop.bodies["POST /themes/ai-runs"])
    .toMatchObject({ continues_run_id: id("b", 3) });
});

test("the steps are announced one after another", async ({ page }) => {
  const shop = await openChat(page, { runs: [working()] });
  const said = page.getByRole("main").getByRole("status").first();
  await expect(said).toHaveText("AI is reading your theme.");
  shop.steps = [wrote];
  await expect(said).toHaveText("AI is changing the theme.");
  set(shop, { revision_id: id("a", 12), revision_number: 12 }, building(12));
  await expect(said).toHaveText(/^We are checking the new version/);
  set(shop, { status: "succeeded" }, version(12));
  await expect(said).toHaveText(/^Do you like it\?/);
});

for (const key of ["Enter", "Tab"]) {
  test(`${key} in the old build cannot hold back the new one, which takes over the focus`, async ({
    page,
  }) => {
    const shop = await openChat(page, {
      runs: [run(1, { status: "running" })],
      versions: [building(12), live()],
      steps: [wrote],
    });
    await expect(shown(page).getByRole("heading")).toHaveText("Verzia 12");
    await shown(page).getByRole("link", { name: "Tašky" }).focus();
    await expect(frame(page)).toBeFocused();
    let answer = () => {};
    shop.slow = { page: new Promise<void>((resolve) => (answer = resolve)) };
    const second = { revision_id: id("a", 13), revision_number: 13 };
    set(shop, second, version(13), building(12, { status: "failed" }));
    await expect(frame(page)).toHaveAttribute("src", /\/\/preview-13--/);
    await expect(frame(page)).toBeFocused();
    if (key === "Enter") await page.keyboard.press(key);
    answer();
    await expect(shown(page).getByRole("heading")).toHaveText("Verzia 13");
    await expect(frame(page)).toBeFocused();
    if (key === "Tab") {
      await page.keyboard.press(key);
      await expect(shown(page).getByRole("link", { name: "Tašky" })).toBeFocused();
    }
  });
}

test("the keyboard keeps its place while pictures are added", async ({ page }) => {
  await openChat(page);
  const file = chat(page).getByLabel("Pictures (up to 3)");
  const choose = async (name: string, buffer = "x") => {
    const chooser = page.waitForEvent("filechooser");
    await page.keyboard.press("Enter");
    const picture = { name, mimeType: "image/png", buffer: Buffer.from(buffer) };
    await (await chooser).setFiles(picture);
  };
  await file.focus();
  await choose("broken.png", "broken");
  await expect(chat(page).getByRole("alert")).toBeVisible();
  await expect(file, "after a refusal").toBeFocused();
  for (const name of ["shop.png", "b.png"]) {
    await choose(name);
    await expect(chat(page).getByText(name)).toBeVisible();
    await expect(file, "after a success").toBeFocused();
  }
  await choose("c.png");
  await expect(file).toHaveCount(0);
  const chosen = chat(page).getByRole("list").filter({ hasText: "shop.png" });
  await expect(chosen, "the picker is gone").toBeFocused();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(file, "after a picture was removed").toBeFocused();
});
