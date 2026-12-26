import { expect, type Page, test } from "@playwright/test";
import { lookPreviewScript } from "../../apps/edge/src/look-preview.ts";
import { expectAccessible, tooWide } from "./support.ts";

const TENANT = "0193d1f0-0000-7000-8000-000000000001";
const LIVE = "0193d1f0-0000-7000-8000-000000000011";
const OTHER = "0193d1f0-0000-7000-8000-000000000002";
const LOOK = "0193d1f0-0000-7000-8000-0000000000c2";
const HOMES = ["0193d1f0-0000-7000-8000-0000000000d1", "0193d1f0-0000-7000-8000-0000000000d2"];
const NOW = { theme: LIVE, look: null as string | null, home: HOMES[0] };
const TOKENS = {
  colors: { buy: "#2448c9", "buy-hover": "#1c3aa8", background: "#ffffff", foreground: "#111317" },
  fonts: { sans: "Figtree, sans-serif" },
  radius: { md: "12px" },
};
const PAIRS = [
  { text: "foreground", on: "background", min: 4.5 },
  { text: "buy-label", on: "buy", min: 4.5 },
];

type Json = Record<string, unknown>;
interface Shop {
  answer: Json;
  look?: Json;
  home?: Json;
  sent: string[];
  bodies: Record<string, Json>;
  headers: Record<string, string | undefined>;
  refuse: Record<string, string>;
  sorting?: Promise<void>;
  storefront?: string;
}

const buy = (value: string, more: Json = {}) => ({
  answer: "changes",
  made_for: NOW,
  tokens: { colors: { buy: value } },
  texts: [],
  ...more,
});
const shopWith = (answer: Json, more: Partial<Shop> = {}): Shop => ({
  answer,
  sent: [],
  bodies: {},
  headers: {},
  refuse: {},
  ...more,
});

async function open(page: Page, shop: Shop, locale = "en"): Promise<void> {
  const cors = {
    "access-control-allow-origin": "*",
    "access-control-allow-headers": "*",
    "access-control-allow-methods": "*",
  };
  const now = Math.floor(Date.now() / 1000);
  const claims = { sub: "owner", email: "owner@lnen.example", exp: now + 3600, iat: now };
  const part = (v: object) => Buffer.from(JSON.stringify(v)).toString("base64url");
  await page.addInitScript((l) => localStorage.setItem("admin.locale", l), locale);
  await page.route("**/api/auth/token", (route) =>
    route.fulfill({ json: { token: `${part({ alg: "EdDSA" })}.${part(claims)}.x` } }),
  );
  await page.route(/\/\/api\.[^/]+\//, async (route) => {
    const request = route.request();
    const { pathname, port, protocol } = new URL(request.url());
    const path = pathname.replace("/admin/v1", "");
    const call = `${request.method()} ${path}`;
    if (!["GET", "OPTIONS"].includes(request.method())) {
      shop.sent.push(call);
      shop.bodies[call] = request.postDataJSON() ?? {};
      shop.headers[call] = request.headers()["x-tenant-id"];
    }
    if (call === "POST /themes/ai-wishes") await shop.sorting;
    const code = shop.refuse[call];
    if (code)
      return route.fulfill({
        headers: cors,
        status: 409,
        contentType: "application/problem+json",
        json: { type: "about:blank", title: "Refused", status: 409, code },
      });
    const theme = shop.look?.revision_id ?? LIVE;
    const link = { url: `${protocol}//preview-1--demo.localhost:${port}/?preview_token=${theme}` };
    const answers: Record<string, unknown> = {
      "GET /me": {
        user_id: "owner",
        email: claims.email,
        is_superadmin: false,
        memberships: [
          { tenant_id: TENANT, name: "Demo", slug: "demo", role: "owner" },
          { tenant_id: OTHER, name: "Second", slug: "second", role: "owner" },
        ],
      },
      "GET /themes/revisions": {
        items: [
          {
            id: LIVE,
            number: 1,
            origin: "custom",
            change: "default",
            status: "published",
            artifact_id: "live",
            created_by: "owner",
            created_at: "2026-12-01T00:00:00Z",
            status_changed_at: "2026-12-01T00:00:00Z",
            published_at: "2026-12-01T00:00:00Z",
            active: true,
            has_source: true,
            failures: [],
          },
        ],
      },
      "GET /themes/ai-runs": { items: [], provider: "fake" },
      "POST /themes/ai-wishes": shop.answer,
      "GET /themes/look": {
        revision_id: LIVE,
        version: null,
        tokens: TOKENS,
        fonts: ["Figtree, sans-serif"],
        contrast: PAIRS,
        theme_test: null,
        ...shop.look,
      },
      "POST /themes/direct-changes": { theme: LIVE, look: LOOK, home: HOMES[1] },
      "GET /home": {
        revision: { live: HOMES[0], draft: null },
        hero: {},
        sections: [
          { id: "featured", type: "products", layout: "row", source: { kind: "automatic" } },
        ],
        draft: null,
        supported_sections: ["hero", "products"],
        missing_translations: [],
        empty_sections: [],
        standard: {
          title: { cs: "Nové kousky", sk: "Nové kúsky" },
          subtitle: { cs: "Demo", sk: "Demo" },
          cta: { cs: "Nakupovat", sk: "Nakupovať" },
        },
        ...shop.home,
      },
    };
    const answer = call.endsWith("/preview") ? link : answers[call];
    if (!answer && request.method() !== "GET") return route.fulfill({ headers: cors, status: 204 });
    return route.fulfill({ headers: cors, json: answer ?? { items: [] } });
  });
  await page.route(/\/\/preview-\d+--/, (route) => {
    if (new URL(route.request().url()).pathname === "/_p/look-preview.js")
      return route.fulfill({
        contentType: "text/javascript",
        body: lookPreviewScript(new URL(page.url()).origin),
      });
    return route.fulfill({
      contentType: "text/html",
      body:
        shop.storefront ??
        `<!doctype html><html lang="sk"><title>Shop</title><main><section><h1>Nové kúsky</h1></section></main>
        <script>
          addEventListener("message", (e) => {
            if (e.data.type === "look-preview") document.body.dataset.buy = e.data.tokens.colors.buy;
            if (e.data.type === "edit-text") document.querySelector("h1").textContent = e.data.texts[0].text;
          });
          parent.postMessage({ type: "look-preview-ready" }, "*");
        </script></html>`,
    });
  });
  await page.goto("/themes");
}

const ask = async (page: Page, wish: string) => {
  const ai = page.getByRole("region", { name: /Change with AI/ });
  await ai.getByRole("textbox", { name: "What should change?" }).fill(wish);
  await ai.getByRole("button", { name: "Prepare the change" }).click();
};
const paid = (shop: Shop) => shop.sent.filter((call) => /ai-(wishes|runs)$/.test(call));
const direct = (page: Page) => page.getByRole("region", { name: "This can be done right away" });

test("a colour and a text are shown first, go to the shop with one click and come back", async ({
  page,
}) => {
  const texts = [{ section: "hero", part: "heading", locale: "sk", text: "Leto je tu" }];
  const shop = shopWith(buy("#17703e", { texts }));
  await open(page, shop);
  await ask(page, "Green buy button, headline „Leto je tu“");
  const answer = direct(page);
  const changes = answer.getByRole("list", { name: "What changes" });
  await expect(changes.getByRole("listitem").nth(0)).toHaveText(/Buy button.*#2448c9.*#17703e/);
  await expect(changes.getByRole("listitem").nth(1)).toHaveText(
    /Main banner, Heading \(Slovak\).*“Nové kúsky”.*“Leto je tu”/,
  );
  const shown = answer.locator("iframe").contentFrame();
  await expect(shown.locator("body")).toHaveAttribute("data-buy", "#17703e");
  await expect(shown.getByRole("heading")).toHaveText("Leto je tu");
  expect(shop.sent.filter((c) => !c.endsWith("/preview"))).toEqual(["POST /themes/ai-wishes"]);
  await expectAccessible(page, "a change to decide on");

  await answer.getByRole("button", { name: "Put it in the shop" }).click();
  await expect(answer.getByText("It is in your shop.")).toBeVisible();
  expect(shop.sent.filter((c) => !c.endsWith("/preview"))).toEqual([
    "POST /themes/ai-wishes",
    "POST /themes/direct-changes",
  ]);
  const { answer: _, ...sorted } = shop.answer;
  expect(shop.bodies["POST /themes/direct-changes"]).toEqual(sorted);
  await expect(changes.getByRole("listitem").nth(0)).toHaveText(/#2448c9.*#17703e/);

  const undo = "POST /themes/direct-changes/undo";
  shop.refuse = { [undo]: "shop_changed" };
  await answer.getByRole("button", { name: "Take it back" }).click();
  await expect(answer.getByRole("alert")).toHaveText(/Choose an earlier version in the history/);
  shop.refuse = {};
  await answer.getByRole("button", { name: "Take it back" }).click();
  await expect(answer.getByText("Taken back.")).toBeVisible();
  expect(shop.bodies[undo]).toEqual({ theme: LIVE, look: LOOK, home: HOMES[1] });
});

for (const goes of ["to another shop", "to another page"] as const) {
  test(`a wish whose maker went ${goes} starts nothing`, async ({ page }) => {
    let sorted = () => {};
    const shop = shopWith(
      { answer: "needs_edit" },
      { sorting: new Promise<void>((resolve) => (sorted = resolve)) },
    );
    await open(page, shop);
    await ask(page, "Something nicer");
    await expect.poll(() => paid(shop)).toEqual(["POST /themes/ai-wishes"]);
    if (goes === "to another shop") {
      await page.getByRole("button", { name: /^Shop: / }).click();
      await page.getByRole("menuitem", { name: "Second" }).click();
    } else await page.getByRole("link", { name: "Home", exact: true }).click();
    await expect(page.getByRole("heading", { level: 1, name: "Home" })).toBeAttached();
    const answered = page.waitForResponse(/ai-wishes/);
    sorted();
    await answered;
    await page.waitForTimeout(300);
    expect(paid(shop), "the full edit never starts").toEqual(["POST /themes/ai-wishes"]);
    expect(shop.headers["POST /themes/ai-wishes"]).toBe(TENANT);
  });
}

test("a shop that changed since is said before the click and after it, with one next step", async ({
  page,
}) => {
  const publish = "POST /themes/direct-changes";
  const shop = shopWith(buy("#17703e"), { refuse: { [publish]: "shop_changed" } });
  await open(page, shop);
  await ask(page, "Green buy button");
  const card = direct(page);
  const put = card.getByRole("button", { name: "Put it in the shop" });
  await expect(put).toBeVisible();
  shop.look = { version: LOOK };
  await put.click();
  await expect(card.getByRole("alert")).toHaveText(/^Somebody changed the shop/);
  await expect(put).toHaveCount(0);

  shop.refuse = {};
  shop.answer = buy("#17703e", { made_for: { ...NOW, look: LOOK } });
  await card.getByRole("button", { name: "Prepare it again" }).click();
  await put.click();
  await expect(card.getByText("It is in your shop.")).toBeVisible();
  expect(shop.bodies["POST /themes/ai-wishes"]).toEqual({ wish: "Green buy button" });
  expect(shop.bodies[publish]).toMatchObject({ made_for: { look: LOOK } });

  shop.look = {};
  await page.reload();
  await ask(page, "Green buy button");
  await expect(card.getByRole("alert")).toHaveText(/^Somebody changed the shop/);
});

for (const [click, answer] of [
  ["Discard", buy("#aa0000")],
  ["Discard", { answer: "needs_edit" }],
  ["Put it in the shop", buy("#aa0000")],
  ["Put it in the shop", { answer: "as_today" }],
] as const) {
  test(`${click} while a follow-up is sorted holds, whatever comes: ${answer.answer}`, async ({
    page,
  }) => {
    const shop = shopWith(buy("#17703e"));
    await open(page, shop);
    await ask(page, "Green buy button");
    const button = direct(page).getByRole("button", { name: click });
    await expect(button).toBeVisible();
    let sorted = () => {};
    shop.sorting = new Promise<void>((resolve) => (sorted = resolve));
    shop.answer = answer;
    await ask(page, "or red");
    await expect.poll(() => paid(shop)).toHaveLength(2);
    await button.click();
    const undo = direct(page).getByRole("button", { name: "Take it back" });
    if (click === "Discard") await expect(direct(page)).toHaveCount(0);
    else await expect(undo).toBeVisible();
    const answered = page.waitForResponse(/ai-wishes/);
    sorted();
    await answered;
    await page.waitForTimeout(300);
    if (click === "Discard") await expect(direct(page)).toHaveCount(0);
    else {
      await expect(undo).toBeVisible();
      await expect(direct(page).getByRole("listitem")).toHaveText([/#17703e/]);
    }
    expect(paid(shop), "no full edit starts").not.toContain("POST /themes/ai-runs");
    const box = page.getByRole("textbox", { name: "What should change?" });
    await expect(box, "the wish stays where it was sent").toHaveValue("or red");
    await expect(box).toBeEnabled();
  });
}

test("a change prepared again keeps the refused follow-up and shows the theme of now", async ({
  page,
}) => {
  const texts = [{ section: "hero", part: "heading", locale: "sk", text: "Leto je tu" }];
  const shop = shopWith(buy("#17703e", { texts }));
  await open(page, shop);
  await ask(page, "Green buy button, headline „Leto je tu“");
  const card = direct(page);
  await expect(card.locator("iframe")).toHaveAttribute("src", new RegExp(LIVE));
  shop.refuse = { "POST /themes/ai-wishes": "shop_changed" };
  shop.look = { revision_id: OTHER };
  await ask(page, "and square corners");
  await expect(card.getByRole("alert")).toHaveText(/^Somebody changed the shop/);
  shop.refuse = {};
  shop.answer = buy("#17703e", { texts, made_for: { ...NOW, theme: OTHER } });
  await card.getByRole("button", { name: "Prepare it again" }).click();
  await expect(card.getByRole("button", { name: "Put it in the shop" })).toBeVisible();
  expect(shop.bodies["POST /themes/ai-wishes"]).toEqual({
    wish: "Green buy button, headline „Leto je tu“\nand square corners",
  });
  await expect(card.locator("iframe")).toHaveAttribute("src", new RegExp(OTHER));
});

test("a text is published also when the home page did not load", async ({ page }) => {
  const texts = [{ section: "hero", part: "heading", locale: "sk", text: "Leto je tu" }];
  const shop = shopWith(buy("#17703e", { texts }), { refuse: { "GET /home": "no_live_theme" } });
  await open(page, shop);
  await ask(page, "x");
  await direct(page).getByRole("button", { name: "Put it in the shop" }).click();
  await expect(direct(page).getByText("It is in your shop.")).toBeVisible();
  expect(shop.bodies["POST /themes/direct-changes"]).toMatchObject({ texts });
});

const PARAGRAPHS = ["Šijeme v Žiline.", "Druhý odsek.", "Tretí odsek."];
test("the preview shows a section text as it goes live, long and in paragraphs", async ({
  page,
}) => {
  const story = {
    id: "s-1",
    type: "text_picture",
    heading: { sk: "O nás" },
    text: { sk: PARAGRAPHS.join("\n") },
  };
  const said = (text: string) => ({
    answer: "changes",
    made_for: NOW,
    tokens: {},
    texts: [{ section: "s-1", part: "text", locale: "sk", text }],
  });
  const long = `${"Šijeme z ľanu. ".repeat(39).trim()}!`;
  expect(long.length).toBeGreaterThan(500);
  const shop = shopWith(said(long), {
    home: { sections: [story] },
    storefront: `<!doctype html><html lang="sk"><title>Shop</title>
      <main><section><h1>Nové kúsky</h1><p>Demo</p></section>
      <section id="s-1"><div><h2>O nás</h2>${PARAGRAPHS.map((p) => `<p class="lead">${p}</p>`).join("")}
      <a href="/pages/o-nas">Viac</a></div></section></main>
      <script src="/_p/look-preview.js"></script></html>`,
  });
  await open(page, shop);
  await ask(page, "x");
  const shown = direct(page).locator("iframe").contentFrame().locator("#s-1 p.lead");
  await expect(shown).toHaveText([long]);
  shop.answer = said("Prvý.\n\nDruhý.\nTretí.\nŠtvrtý.");
  await ask(page, "y");
  await expect(shown).toHaveText(["Prvý.", "Druhý.", "Tretí.", "Štvrtý."]);
  await expect(direct(page).locator("iframe").contentFrame().getByText("Demo")).toBeVisible();
  expect(shop.bodies["POST /home/preview"]).toEqual({ locale: "sk", live: true });
});

test("the next wish joins the one that waits, and the full edit can be asked for instead", async ({
  page,
}) => {
  const shop = shopWith(buy("#17703e"));
  await open(page, shop);
  await ask(page, "Green buy button");
  await expect(direct(page).getByRole("listitem")).toHaveCount(1);
  const both = { colors: { buy: "#17703e" }, radius: { md: "0" } };
  shop.answer = buy("", { tokens: both });
  await ask(page, "and square corners");
  await expect(direct(page).getByRole("listitem")).toHaveCount(2);
  expect(shop.bodies["POST /themes/ai-wishes"]).toEqual({
    wish: "and square corners",
    waiting: { made_for: NOW, tokens: { colors: { buy: "#17703e" } }, texts: [] },
  });
  await direct(page)
    .getByRole("button", { name: /^Let AI edit the theme/ })
    .click();
  await expect(direct(page)).toHaveCount(0);
  expect(shop.bodies["POST /themes/ai-runs"]).toEqual({
    prompt: "Green buy button\nand square corners",
  });
});

test("a wish that takes the waiting one back leaves nothing to publish", async ({ page }) => {
  const shop = shopWith(buy("#17703e"));
  await open(page, shop);
  await ask(page, "Green buy button");
  await expect(direct(page)).toBeVisible();
  shop.answer = { answer: "as_today" };
  await ask(page, "blue again");
  await expect(page.getByText("Your shop looks like that today")).toBeVisible();
  await expect(direct(page)).toHaveCount(0);
});

test("an unclear wish goes to the full edit and nothing to change is said", async ({ page }) => {
  const shop = shopWith({ answer: "needs_edit" });
  await open(page, shop);
  await ask(page, "Something nicer");
  await expect
    .poll(() => shop.bodies["POST /themes/ai-runs"])
    .toEqual({
      prompt: "Something nicer",
    });
  await expect(direct(page)).toHaveCount(0);
  shop.answer = { answer: "no_change" };
  await ask(page, "Blue buy button");
  await expect(page.getByText("Your shop looks like that already")).toBeVisible();
  expect(shop.sent.filter((c) => c === "POST /themes/ai-runs")).toHaveLength(1);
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
    { look: { theme_test: { id: LIVE, name: "Colours", look_test: true } } },
    /after the test Colours ends/,
    "Open the test",
  ],
] as const) {
  test(`a change ${name} says why it waits and offers the next step`, async ({ page }) => {
    const shop = shopWith(answer, more);
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, shop);
    await ask(page, "x");
    const card = direct(page);
    await expect(card.getByRole("alert")).toHaveText(says);
    await expect(card.getByRole("button", { name: "Put it in the shop" })).toHaveCount(0);
    if (link) await expect(card.getByRole("link", { name: link })).toBeVisible();
    else await expect(card.getByRole("button", { name: /^Let AI edit the theme/ })).toBeVisible();
    expect(await tooWide(page)).toEqual([]);
    await expectAccessible(page, `a change ${name}`);
  });
}
