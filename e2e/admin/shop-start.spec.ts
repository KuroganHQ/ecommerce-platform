import { expect, type Locator, type Page, test } from "@playwright/test";
import { admin, id, type Json, live, version } from "./mock-shop.ts";
import { expectAccessible, tooWide } from "./support.ts";

const START = "/admin/v1/ai/shop-start";
const DESCRIPTION = "We sell handmade mugs to people who like slow mornings.";
const PRESET = version(2, { change: "preset", preset: "drevo", parent_id: live.id });

const hero = {
  title: { cs: "Hrnky pro klidná rána", en: "Mugs for slow mornings" },
  subtitle: { cs: "Točené ručně.", en: "Thrown by hand." },
  cta: { cs: "Vybrat hrnek", en: "Choose a mug" },
};
const proposal = (more: Json = {}): Json => ({
  id: id("b", 9),
  status: "ready",
  input: { description: DESCRIPTION, products: ["Morning mug"] },
  theme: {
    preset: "drevo",
    look: { colors: { buy: "#1f6b3a" }, fonts: {} },
    approved: null,
  },
  home: {
    hero,
    sections: [
      {
        id: "s-start1",
        type: "text_picture",
        heading: { cs: "O hrncích", en: "About the mugs" },
        text: { cs: "Každý je jiný.", en: "Each one is different." },
        image_side: "right",
      },
    ],
    to_check: [
      { language: "cs", text: "V Praze doručíme zdarma." },
      { language: "en", text: "Free delivery in Prague." },
    ],
    approved: false,
  },
  products: [
    {
      name: "Morning mug",
      short_description: "A mug for coffee.",
      description_html: "<p>A mug for slow mornings.</p>",
      language: "cs",
      to_check: [],
      product_id: null,
    },
  ],
  numbers_removed: true,
  error: null,
  created_at: "2026-12-28T10:00:00Z",
  ...more,
});

const usage = (more: Json = {}): Json => ({
  provider: "fake",
  model: "fake",
  month_start: "2026-12-01T00:00:00Z",
  tokens_used: 0,
  tokens_quota: 2_000_000,
  cost_micros: 0,
  by_feature: [],
  ...more,
});

interface State {
  start: Json | null;
  usage?: Json;
  ask?: () => { status: number; json: Json } | "lost" | undefined;
  approve?: (part: Json) => { status: number; json: Json } | "lost" | undefined;
  answered?: (part: Json) => Promise<void>;
}

const taken = (start: Json, part: Json): Json => {
  const done = structuredClone(start) as {
    theme: Json;
    home: Json;
    products: Json[];
  };
  if (part.part === "home") done.home.approved = true;
  if (part.part === "theme") done.theme.approved = { revision_id: PRESET.id };
  if (part.part === "product") (done.products[0] as Json).product_id = id("c", 1);
  return done as unknown as Json;
};

async function open(page: Page, state: State, locale = "en") {
  const shop = await admin(
    page,
    {
      answer: async (path) => {
        const ok = (json: Json, status = 200) => ({ status, json });
        if (path.endsWith("/ai/usage")) return ok(state.usage ?? usage());
        if (path === `GET ${START}`) return ok({ proposal: state.start });
        if (path === `POST ${START}`) {
          const special = state.ask?.();
          if (special) return special;
          state.start = { ...proposal(), status: "pending", theme: null, home: null, products: [] };
          return ok(state.start, 202);
        }
        if (path.endsWith("/approve") && state.start) {
          const part = shop.sent.at(-1)?.body as Json;
          const special = state.approve?.(part);
          if (special) return special;
          if (part.part === "theme") shop.versions = [{ ...PRESET, status: "building" }, live];
          state.start = taken(state.start, part);
          const answer = ok(state.start);
          await state.answered?.(part);
          return answer;
        }
        if (path.endsWith("/themes/presets"))
          return ok({
            current: "zaklad",
            items: ["zaklad", "drevo"].map((key) => ({
              key,
              name: { cs: key, sk: key, en: key === "drevo" ? "Wood" : "Basic" },
              audience: { cs: "Pro řemeslo.", sk: "Pre remeslo.", en: "For craft." },
              picture: "data:image/gif;base64,R0lGODlhAQABAAAAACw=",
            })),
          });
        return undefined;
      },
    },
    locale,
  );
  await page.goto("/start");
  return shop;
}

const card = (page: Page, name: string) => page.getByRole("region", { name });

const confirmTexts = async (part: Locator) => {
  if (await part.getByRole("checkbox").isChecked()) return;
  await part.getByText(/^I have checked/).click();
};
const publishHome = async (page: Page) => {
  await confirmTexts(card(page, "Home page"));
  await card(page, "Home page").getByRole("button", { name: "Publish the home page" }).click();
};
const ownContent = (part: Json) =>
  part.replace
    ? undefined
    : { status: 409, json: { code: "shop_has_content", status: 409 } as Json };

test("the owner describes the shop and gets a proposal", async ({ page }) => {
  const state: State = { start: null };
  const shop = await open(page, state);
  await expectAccessible(page, "describe a shop");
  const ask = page.getByRole("button", { name: "Prepare a proposal" });
  await ask.click();
  const description = page.getByLabel("What do you sell, and to whom?");
  await expect(description).toBeFocused();
  await expect(page.getByText("Write at least one sentence")).toBeVisible();
  expect(shop.sent).toEqual([]);

  await description.fill(DESCRIPTION);
  await page.getByLabel("Product 1").fill("Morning mug");
  await page.getByLabel("Product 1").press("Enter");
  await expect(page.getByText("We are preparing the proposal.")).toBeVisible();
  expect(shop.sent).toMatchObject([
    { path: START, body: { description: DESCRIPTION, products: ["Morning mug"] } },
  ]);
  state.start = proposal();
  await expect(card(page, "Home page")).toContainText("Mugs for slow mornings");
  await expect(page.getByRole("status").first()).toHaveText("The proposal is ready.");
  await expect(page.getByText("We left out sentences with a number")).toBeVisible();
  await expect(page.getByText("AI wrote the texts. You answer for what your shop")).toBeVisible();
  await expectAccessible(page, "proposal of a shop");
});

test("each part is approved on its own, also while the look is being built", async ({ page }) => {
  const state: State = { start: proposal() };
  const shop = await open(page, state);
  await card(page, "Look: Wood").getByRole("button", { name: "Prepare the look" }).press("Enter");
  await expect(card(page, "Look: Wood")).toContainText("usually takes one to three minutes");
  await expect(page.locator("#start-theme")).toBeFocused();

  await expect(card(page, "Home page")).toContainText("Free delivery in Prague.");
  await publishHome(page);
  await expect(card(page, "Home page")).toContainText("The home page is published");
  await card(page, "Product: Morning mug").getByRole("checkbox").press("Space");
  await page.getByRole("button", { name: "Create a draft: Morning mug" }).click();
  await expect(card(page, "Product: Morning mug").getByRole("link")).toHaveAttribute(
    "href",
    `/products/${id("c", 1)}`,
  );
  expect(shop.sent.map((s) => s.body)).toEqual([
    { part: "theme", with_look: true, replace: false },
    { part: "home", replace: false, texts_checked: true },
    { part: "product", number: 0, texts_checked: true },
  ]);

  shop.versions = [PRESET, live];
  await card(page, "Look: Wood").getByRole("button", { name: "Publish the look" }).click();
  await expect(page.getByRole("dialog")).toContainText("Publish version 2");
  await page.keyboard.press("Escape");
  await expectAccessible(page, "approved parts");
});

test("texts are used only after the owner confirms having checked them", async ({ page }) => {
  const shop = await open(page, { start: proposal() });
  const home = card(page, "Home page");
  await expect(home.getByRole("listitem").filter({ hasText: "V Praze" })).toHaveAttribute(
    "lang",
    "cs",
  );
  await expect(
    page.getByText("A mug for slow mornings.").locator("xpath=ancestor::*[@lang][1]"),
  ).toHaveAttribute("lang", "cs");
  const publish = home.getByRole("button", { name: "Publish the home page" });
  await publish.press("Enter");
  await expect(home.getByRole("checkbox")).toBeFocused();
  await expect(home.getByRole("checkbox")).toHaveAccessibleDescription(
    "Check the sentences marked above with extra care.",
  );
  await expect(home.getByText("Check the texts first")).toBeVisible();
  await expectAccessible(page, "texts not checked yet");
  await page.getByRole("button", { name: "Create a draft: Morning mug" }).click();
  expect(shop.sent).toEqual([]);
  await home.getByRole("checkbox").press("Space");
  await expect(home.getByText("Check the texts first")).toHaveCount(0);
  await publish.press("Enter");
  await expect(home).toContainText("The home page is published");
});

test("a shop with its own page is asked before it is replaced", async ({ page }) => {
  const shop = await open(page, { start: proposal(), approve: ownContent });
  await publishHome(page);
  const question = page.getByRole("dialog", { name: "Replace your home page?" });
  await question.getByRole("button", { name: "Cancel" }).click();
  await expect(card(page, "Home page")).not.toContainText("The home page is published");
  await publishHome(page);
  await question.getByRole("button", { name: "Replace the page" }).click();
  await expect(card(page, "Home page")).toContainText("The home page is published");
  expect(shop.sent.map((s) => s.body)).toEqual([
    { part: "home", replace: false, texts_checked: true },
    { part: "home", replace: false, texts_checked: true },
    { part: "home", replace: true, texts_checked: true },
  ]);
});

test("a yes to one proposal does not count for the next one", async ({ page }) => {
  const state: State = { start: proposal() };
  state.approve = (part) => {
    state.start = proposal({ id: id("b", 10) });
    return ownContent(part);
  };
  const shop = await open(page, state);
  await publishHome(page);
  await expect(card(page, "Home page").getByRole("checkbox")).not.toBeChecked();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  expect(shop.sent).toHaveLength(1);
});

test("a look prepared again asks about the colours set meanwhile", async ({ page }) => {
  const start = taken(proposal(), { part: "theme" });
  const shop = await open(page, { start, approve: ownContent });
  shop.versions = [{ ...PRESET, parent_id: id("a", 9) }, live];
  await page.reload();
  const look = card(page, "Look: Wood");
  await look.getByRole("button", { name: "Publish the look" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Prepare again" }).click();
  const question = page.getByRole("dialog", { name: "Replace your colours and fonts?" });
  await expect(question).toBeVisible();
  expect(shop.sent.map((s) => s.body)).toEqual([
    { part: "theme", with_look: true, replace: false },
  ]);
  await question.getByRole("button", { name: "Replace" }).click();
  await expect(question).toHaveCount(0);
  expect(shop.sent.at(-1)?.body).toEqual({ part: "theme", with_look: true, replace: true });
});

test("a slower answer does not bring back the button of a finished part", async ({ page }) => {
  let release = () => {};
  const slow = new Promise<void>((resolve) => {
    release = resolve;
  });
  await open(page, {
    start: proposal(),
    answered: async (part) => {
      if (part.part === "home") await slow;
    },
  });
  await publishHome(page);
  const product = card(page, "Product: Morning mug");
  await confirmTexts(product);
  await product.getByRole("button").click();
  await expect(product).toContainText("The draft is ready");
  release();
  await expect(card(page, "Home page")).toContainText("The home page is published");
  await expect(card(page, "Home page").getByRole("button", { name: "Publish" })).toHaveCount(0);
  await expect(product).toContainText("The draft is ready");
});

test("the same form keeps its key until its answer comes, a new try has a new one", async ({
  page,
}) => {
  const keys: string[] = [];
  page.on("request", (r) => {
    if (r.method() === "POST" && r.url().endsWith(START))
      keys.push(r.headers()["idempotency-key"] ?? "");
  });
  const state: State = { start: null, ask: () => "lost" };
  await open(page, state);
  const ask = page.getByRole("button", { name: "Prepare a proposal" });
  await page.getByLabel("What do you sell, and to whom?").fill(DESCRIPTION);
  await ask.click();
  await expect(page.getByRole("alert")).toContainText("The proposal could not be prepared");
  state.ask = undefined;
  await ask.click();
  await expect(page.getByText("We are preparing the proposal.")).toBeVisible();
  state.start = proposal({ status: "failed", error: "ai_invalid_output" });
  await expect(page.getByRole("alert")).toContainText("The proposal could not be prepared");
  await ask.click();
  await expect(page.getByText("We are preparing the proposal.")).toBeVisible();
  expect(keys).toHaveLength(3);
  expect(keys[0]).toMatch(/\S/);
  expect(keys[1]).toBe(keys[0]);
  expect(keys[2]).not.toBe(keys[0]);
});

test("a lost answer leaves the part to be approved again", async ({ page }) => {
  const state: State = { start: proposal(), approve: () => "lost" };
  await open(page, state);
  const home = card(page, "Home page");
  await publishHome(page);
  await expect(home.getByRole("alert").first()).toContainText("This part could not be used");
  state.approve = undefined;
  await home.getByRole("button", { name: "Publish the home page" }).click();
  await expect(home).toContainText("The home page is published");
});

for (const [name, now, title] of [
  ["AI is off", { provider: "disabled" }, "AI is not available in this shop now"],
  ["the allowance is used up", { tokens_used: 2_000_000 }, "used up its monthly AI allowance"],
] as const)
  test(`when ${name} the owner reads what to do instead`, async ({ page }) => {
    await open(page, { start: null, usage: usage(now) });
    const main = page.getByRole("main");
    await expect(main).toContainText(title);
    await expect(main.getByRole("textbox")).toHaveCount(0);
    for (const [link, href] of [
      ["Choose a theme and colours", "/themes"],
      ["Edit the home page", "/home-page"],
      ["Add the first product", "/products/new"],
    ] as const)
      await expect(main.getByRole("link", { name: link })).toHaveAttribute("href", href);
    await expectAccessible(page, `shop start when ${name}`);
  });

test("a failed proposal keeps the words of the owner", async ({ page }) => {
  await open(page, { start: proposal({ status: "failed", error: "ai_invalid_output" }) });
  await expect(page.getByRole("alert")).toContainText("The proposal could not be prepared");
  await expect(page.getByLabel("What do you sell, and to whom?")).toHaveValue(DESCRIPTION);
  await expect(page.getByLabel("Product 1")).toHaveValue("Morning mug");
});

for (const locale of ["cs", "sk", "en"])
  test(`the proposal fits a phone (${locale})`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, { start: proposal() }, locale);
    await expect(page.getByRole("heading", { level: 2 })).toHaveCount(3);
    expect(await tooWide(page)).toEqual([]);
  });
