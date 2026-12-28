import { expect, type Page, test } from "@playwright/test";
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
    own_claims: ["Free delivery in Prague."],
    approved: false,
  },
  products: [
    {
      name: "Morning mug",
      short_description: "A mug for coffee.",
      description_html: "<p>A mug for slow mornings.</p>",
      own_claims: [],
      product_id: null,
    },
  ],
  claims_removed: true,
  replaces_look: false,
  replaces_home: false,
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
  approve?: (part: Json) => { status: number; json: Json } | "lost";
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
          state.start = { ...proposal(), status: "pending", theme: null, home: null, products: [] };
          return ok(state.start, 202);
        }
        if (path.endsWith("/approve") && state.start) {
          const part = shop.sent.at(-1)?.body as Json;
          const special = state.approve?.(part);
          if (special) return special;
          if (part.part === "theme") shop.versions = [{ ...PRESET, status: "building" }, live];
          state.start = taken(state.start, part);
          return ok(state.start);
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
  await expect(page.getByText("We left out sentences that promised something")).toBeVisible();
  await expectAccessible(page, "proposal of a shop");
});

test("each part is approved on its own, also while the look is being built", async ({ page }) => {
  const state: State = { start: proposal() };
  const shop = await open(page, state);
  await card(page, "Look: Wood").getByRole("button", { name: "Prepare the look" }).press("Enter");
  await expect(card(page, "Look: Wood")).toContainText("usually takes one to three minutes");
  await expect(page.locator("#start-theme")).toBeFocused();

  await expect(card(page, "Home page")).toContainText("Free delivery in Prague.");
  await card(page, "Home page").getByRole("button", { name: "Publish the home page" }).click();
  await expect(card(page, "Home page")).toContainText("The home page is published");
  await page.getByRole("button", { name: "Create a draft: Morning mug" }).click();
  await expect(card(page, "Product: Morning mug").getByRole("link")).toHaveAttribute(
    "href",
    `/products/${id("c", 1)}`,
  );
  expect(shop.sent.map((s) => s.body)).toEqual([
    { part: "theme", with_look: true, replace: false },
    { part: "home", replace: false },
    { part: "product", number: 0 },
  ]);

  shop.versions = [PRESET, live];
  await card(page, "Look: Wood").getByRole("button", { name: "Publish the look" }).click();
  await expect(page.getByRole("dialog")).toContainText("Publish version 2");
  await page.keyboard.press("Escape");
  await expectAccessible(page, "approved parts");
});

test("a shop with its own page is asked before it is replaced", async ({ page }) => {
  const state: State = { start: proposal({ replaces_home: true }) };
  const shop = await open(page, state);
  const publish = card(page, "Home page").getByRole("button", { name: "Publish the home page" });
  await publish.click();
  const question = page.getByRole("dialog", { name: "Replace your home page?" });
  await question.getByRole("button", { name: "Cancel" }).click();
  expect(shop.sent).toEqual([]);
  await publish.click();
  await question.getByRole("button", { name: "Replace the page" }).click();
  await expect(card(page, "Home page")).toContainText("The home page is published");
  expect(shop.sent.at(-1)?.body).toEqual({ part: "home", replace: true });
});

test("content that appeared meanwhile brings the question too", async ({ page }) => {
  const state: State = { start: proposal() };
  state.approve = (part) => {
    if (part.replace) return undefined as never;
    return { status: 409, json: { code: "shop_has_content", status: 409 } };
  };
  await open(page, state);
  await card(page, "Home page").getByRole("button", { name: "Publish the home page" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Replace the page" }).click();
  await expect(card(page, "Home page")).toContainText("The home page is published");
});

test("a lost answer leaves the part to be approved again", async ({ page }) => {
  const state: State = { start: proposal(), approve: () => "lost" };
  await open(page, state);
  const home = card(page, "Home page");
  await home.getByRole("button", { name: "Publish the home page" }).click();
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
