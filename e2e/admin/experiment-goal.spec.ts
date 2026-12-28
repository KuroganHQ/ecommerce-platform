import { expect, type Page, test } from "@playwright/test";
import { tabTo } from "../keyboard";
import {
  admin,
  at,
  DEMO,
  id,
  type Json,
  live,
  liveLook,
  run,
  type Shop,
  version,
} from "./mock-shop.ts";
import { expectAccessible, openPage, tooWide } from "./support.ts";

const main = (page: Page) => page.getByRole("main");
const button = (page: Page, name: string) => main(page).getByRole("button", { name, exact: true });
const GOAL = "/experiments/new?with=ai";
const describe = (page: Page) => page.getByRole("textbox", { name: "What should be different?" });

test("a goal and a description start a version for a test", async ({ page }) => {
  const shop = await admin(page);
  shop.answer = async (path) => {
    if (!path.startsWith("POST") || !path.endsWith("/ai-runs")) return undefined;
    shop.runs = [run(1, { status: "running", revision_id: null, revision_number: null })];
    return { status: 201, json: shop.runs[0] ?? {} };
  };
  await page.goto("/experiments");
  await main(page).getByRole("link", { name: "New test" }).first().click();
  await page.getByLabel("What version A is compared with").selectOption("ai");
  await expect(page).toHaveURL(/\/experiments\/new\?with=ai$/);
  await expect(main(page).getByText("The first result is possible in about 8 weeks")).toBeVisible();
  await page.getByRole("radio", { name: "People find a product faster" }).check();
  await describe(page).fill("Show the categories with pictures");
  await button(page, "Prepare the new version").click();
  await expect(page).toHaveURL(new RegExp(`/experiments/new/${id("b", 1)}$`));
  expect(shop.sent).toEqual([
    {
      path: "/admin/v1/themes/ai-runs",
      shop: DEMO,
      body: { prompt: "Show the categories with pictures", test_goal: "find_products" },
    },
  ]);
  await expect(main(page).getByRole("status").first()).toHaveText("AI is reading your theme.");
});

const prepared = {
  id: id("c", 1),
  name: "add-to-cart-r2",
  version: 1,
  status: "draft",
  stop_reason: null,
  promoted_at: null,
  change: { kind: "theme", revision_id: id("a", 2), revision_number: 2 },
  created_at: at(-1),
  started_at: null,
  stopped_at: null,
};
const ready = (): Partial<Shop> => ({ runs: [run(1)], versions: [version(2), live] });
const comparison = `/experiments/new/${id("b", 1)}`;
const both = (page: Page, name = "Both versions") =>
  page.getByRole("region", { name, exact: true });
const pane = (page: Page, name: string) =>
  both(page).getByRole("region", { name: new RegExp(`^${name}`) });
const shows = (page: Page, name: string, number: number, path: string) =>
  expect(pane(page, name).locator("iframe").contentFrame().getByRole("main")).toHaveText(
    new RegExp(`Version ${number}\\s*${path}$`),
  );
const quota = {
  status: 429,
  json: { type: "about:blank", title: "Quota", status: 429, code: "ai_quota_exceeded" },
};

test("both versions stand side by side and one button prepares the test", async ({ page }) => {
  const shop = await admin(page, ready());
  shop.answer = async (path) => {
    if (path !== "POST /admin/v1/experiments") return undefined;
    shop.experiments = [prepared];
    shop.runs = [run(1, { status: "accepted" })];
    return { status: 201, json: prepared };
  };
  await page.goto(comparison);
  await expect(
    page.getByRole("heading", { level: 1, name: "More people add a product to the cart" }),
  ).toBeVisible();
  await shows(page, "Current version", 1, "/");
  await shows(page, "New version", 2, "/");
  await expect(main(page).getByText("Your shop changed since")).toHaveCount(0);
  await expect(button(page, "Accept")).toHaveCount(0);
  await expect(button(page, "Publish")).toHaveCount(0);

  await both(page).getByRole("radio", { name: "Product" }).focus();
  await both(page).getByText("Product", { exact: true }).click();
  await shows(page, "Current version", 1, "/p/yoga");
  await shows(page, "New version", 2, "/p/yoga");
  await both(page).getByText("Computer", { exact: true }).click();
  for (const frame of await both(page).locator("iframe").all())
    await expect.poll(() => frame.evaluate((el: HTMLElement) => el.offsetWidth)).toBe(1280);
  await expectAccessible(page, "both versions of a test");

  await button(page, "Use this version in the test").click();
  await expect(page).toHaveURL(new RegExp(`/experiments/${prepared.id}$`));
  expect(shop.sent.map(({ path, body }) => [path, body])).toEqual([
    [
      "/admin/v1/experiments",
      { name: "add-to-cart-r2", change: { kind: "ai_run", run_id: id("b", 1) } },
    ],
  ]);
  await main(page).getByRole("link", { name: "Compare both versions" }).click();
  await expect(main(page).getByText("Version 2 is in a test.")).toBeVisible();
  await expect(button(page, "Use this version in the test")).toHaveCount(0);
  await expect(main(page).getByRole("link", { name: "Open the test" })).toHaveAttribute(
    "href",
    `/experiments/${prepared.id}`,
  );
});

test("the merchant asks for a change before the test", async ({ page }) => {
  const shop = await admin(page, ready());
  shop.answer = async (path) => {
    if (path !== "POST /admin/v1/themes/ai-runs") return undefined;
    const next = run(2, {
      status: "running",
      continues_run_id: id("b", 1),
      revision_id: null,
      revision_number: null,
    });
    shop.runs = [next, run(1)];
    return { status: 201, json: next };
  };
  await page.goto(comparison);
  await page.getByRole("textbox", { name: "What should change next?" }).fill("Make it green");
  await button(page, "Continue from here").click();
  await expect(
    main(page).getByRole("region", { name: "Steps of this design" }).getByRole("listitem"),
  ).toHaveCount(2);
  await expect(page).toHaveURL(new RegExp(`${comparison}$`));
  expect(shop.sent.map((s) => s.body)).toEqual([
    { prompt: "Make it green", continues_run_id: id("b", 1) },
  ]);
  await expect(button(page, "Use this version in the test")).toHaveCount(0);
  shop.runs = [
    run(2, { continues_run_id: id("b", 1), revision_id: id("a", 3), revision_number: 3 }),
    run(1),
  ];
  shop.versions = [version(3), version(2), live];
  await shows(page, "New version", 3, "/");
  await expect(button(page, "Use this version in the test")).toBeVisible();
});

for (const [name, change] of [
  ["another theme version went live", { versions: [version(3, { active: true }), version(2)] }],
  ["the look was changed", { looks: [{ id: id("c", 9), live: true, published_at: at(-1) }] }],
] as [string, Partial<Shop>][]) {
  test(`a note says that the shop changed: ${name}`, async ({ page }) => {
    await admin(page, { ...ready(), ...change });
    await page.goto(comparison);
    await expect(
      main(page).getByText(
        "Your shop changed since this version was made. The test would compare those changes too.",
      ),
    ).toBeVisible();
    await expect(button(page, "Use this version in the test")).toBeEnabled();
  });
}

test("a prepared test opens the version it holds, also after a follow-up", async ({ page }) => {
  await admin(page, {
    versions: [version(3), version(2), live],
    runs: [run(2, { continues_run_id: id("b", 1) }), run(1, { status: "accepted" })],
    experiments: [prepared],
  });
  await page.goto(`/experiments/${prepared.id}`);
  await main(page).getByRole("link", { name: "Compare both versions" }).click();
  await shows(page, "New version", 2, "/");
  await expect(main(page).getByText("Version 2 is in a test.")).toBeVisible();
  await page.goto(`${comparison}?run=${id("b", 7)}`);
  await shows(page, "New version", 3, "/");
});

for (const [status, notes] of [
  ["draft", 1],
  ["running", 0],
  ["stopped", 0],
] as const) {
  test(`the note about a changed shop and a ${status} test`, async ({ page }) => {
    await admin(page, {
      versions: [version(3, { active: true }), version(2)],
      runs: [run(1, { status: "accepted" })],
      experiments: [{ ...prepared, status }],
    });
    await page.goto(comparison);
    await expect(main(page).getByText("Version 2 is in a test.")).toBeVisible();
    await expect(main(page).getByText(/^Your shop changed since this version/)).toHaveCount(notes);
  });
}

test("a version that failed says why and can be continued", async ({ page }) => {
  await admin(page, {
    versions: [version(2, { status: "failed" }), live],
    runs: [run(1, { status: "failed", error: "checks_failed: the button is too small" })],
  });
  await page.goto("/experiments");
  const row = main(page).getByRole("listitem").filter({ hasText: "Request 1" });
  await expect(row).toContainText("Failed");
  await row.getByRole("link").click();
  await expect(main(page).getByRole("alert")).toContainText("the button is too small");
  await expect(button(page, "Use this version in the test")).toHaveCount(0);
  await expect(page.getByRole("textbox", { name: "What should change next?" })).toBeVisible();
});

test("a merchant who comes back finds the test in preparation", async ({ page }) => {
  await admin(page, {
    versions: [version(4), version(2), live],
    runs: [
      run(3, { chain_id: id("b", 3), prompt: "Bigger button" }),
      run(1, { status: "accepted" }),
    ],
    experiments: [prepared],
  });
  await page.goto("/experiments");
  const list = main(page).getByRole("region", { name: "Prepared tests" });
  await expect(list.getByRole("listitem")).toHaveCount(2);
  await expect(list.getByRole("listitem").nth(0)).toContainText("Bigger button");
  await expect(list.getByRole("listitem").nth(0)).toContainText("Ready for review");
  await expect(list.getByRole("listitem").nth(1)).toContainText("Theme version 2");
  await expectAccessible(page, "tests in preparation");
  await list.getByRole("link", { name: "Bigger button" }).click();
  await expect(page).toHaveURL(new RegExp(`/experiments/new/${id("b", 3)}$`));
  await page.goto(`/experiments/new/${id("b", 8)}`);
  await expect(main(page).getByText("This test is not here")).toBeVisible();
});

test("the theme page neither shows nor offers a version made for a test", async ({ page }) => {
  const shop = await admin(page, {
    versions: [version(2), live],
    runs: [run(1, { status: "accepted" })],
  });
  await page.goto("/themes");
  await expect(main(page).getByRole("link", { name: "Change the shop" })).toBeVisible();
  await main(page).getByText("Show all versions (2)").click();
  const row = main(page).getByRole("row").filter({ hasText: "Version 2" });
  await expect(row).toContainText("Not published");
  await expect(main(page).getByText("is ready to publish")).toHaveCount(0);
  await page.getByRole("button", { name: "Actions: Version 2" }).click();
  await expect(page.getByRole("menuitem", { name: "Preview" })).toBeVisible();
  await expect(page.getByRole("menuitem", { name: "Publish" })).toHaveCount(0);

  await page.goto("/themes/edit");
  await main(page).getByRole("button", { name: "Earlier" }).click();
  await expect(main(page).getByText("No earlier conversations yet.")).toBeVisible();
  await expect(main(page).getByText("Request 1")).toHaveCount(0);

  shop.runs = [run(1, { status: "running" })];
  await page.goto("/themes/edit");
  await expect(main(page).getByText(/^AI is still working on the last request/)).toHaveCount(1);
  await main(page).getByRole("link", { name: "Show what AI is working on" }).click();
  await expect(page).toHaveURL(new RegExp(`${comparison}$`));
});

test("a version made for a test that was live before can be brought back", async ({ page }) => {
  await admin(page, {
    versions: [version(2, { status: "superseded", published_at: at(-30) }), live],
    runs: [run(1, { status: "accepted" })],
  });
  await page.goto("/themes");
  await main(page).getByText("Show all versions (2)").click();
  await page.getByRole("button", { name: "Actions: Version 2" }).click();
  await page.getByRole("menuitem", { name: "Go back to this version" }).click();
  await expect(page.getByRole("dialog", { name: "Go back to version 2?" })).toBeVisible();
});

const tried = (more: Json = {}) =>
  version(2, { change: "preset", preset: "atelier", parent_id: live.id, ...more });

test("a theme tried before the shop changed is prepared again, not published", async ({ page }) => {
  const now = version(3, { change: "upload", status: "published", active: true });
  const shop = await admin(page, {
    versions: [now, tried(), version(1, { status: "superseded" })],
  });
  shop.answer = async (path) => {
    if (path !== "POST /admin/v1/themes/revisions/preset") return undefined;
    const again = tried({ id: id("a", 4), number: 4, status: "building", parent_id: now.id });
    shop.versions = [again, ...shop.versions];
    return { status: 201, json: again };
  };
  await page.goto("/themes");
  await main(page).getByText("Show all versions (3)").click();
  await page.getByRole("button", { name: "Actions: Version 2" }).click();
  await page.getByRole("menuitem", { name: "Publish" }).click();
  const dialog = page.getByRole("dialog", { name: "Version 2 is out of date" });
  await expect(dialog).toContainText("Publishing it would undo that change.");
  await dialog.getByRole("button", { name: "Prepare again" }).click();
  await expect(main(page).getByText("Version 4 is being checked")).toBeVisible();
  expect(shop.sent).toEqual([
    { path: "/admin/v1/themes/revisions/preset", shop: DEMO, body: { preset: "atelier" } },
  ]);
});

test("the winner of a theme test names what of the shop it does not show", async ({ page }) => {
  const running = { ...prepared, status: "running", started_at: at(-60) };
  const shop = await admin(page, { versions: [tried(), live], experiments: [running] });
  const left_out = { edits: ["Phone in the header"], look: ["colors.foreground"] };
  shop.answer = async (path) => {
    if (path === `GET /admin/v1/themes/revisions/${id("a", 2)}`)
      return {
        status: 200,
        json: {
          revision: tried(),
          checks: {},
          tokens: null,
          screenshots: [],
          lost_sections: [],
          left_out,
        },
      };
    if (!path.endsWith("/promote")) return undefined;
    return {
      status: 409,
      json: { type: "about:blank", title: "Conflict", status: 409, code: "preset_outdated" },
    };
  };
  await page.goto(`/experiments/${running.id}`);
  await button(page, "More actions").click();
  await page.getByRole("menuitem", { name: "Use version B for everyone" }).click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText(
    "This theme does not show these changes: “Phone in the header”.",
  );
  await expect(dialog).toContainText("These colours of yours would be hard to read in it");
  await dialog.getByRole("button", { name: "Publish version 2 for everyone" }).click();
  const refused = main(page).getByRole("alert").filter({ hasText: "Prepare it again" });
  await expect(refused.getByRole("link")).toHaveAttribute("href", "/themes");
});

const leave = {
  "another shop": async (page: Page) => {
    await page.getByRole("button", { name: /^Shop: / }).click();
    await page.getByRole("menuitem", { name: "Other" }).click();
    await expect(page.getByRole("button", { name: "Shop: Other" })).toBeVisible();
    await openPage(page, "Analytics", "A/B tests");
  },
  "another page": async (page: Page) => {
    await main(page).getByRole("link", { name: "A/B tests", exact: true }).click();
  },
};

for (const [where, go] of Object.entries(leave)) {
  for (const [what, path, press] of [
    ["the goal form", GOAL, "Prepare the new version"],
    ["the comparison", comparison, "Use this version in the test"],
  ] as const) {
    test(`a late answer to ${what} changes nothing in ${where}`, async ({ page }) => {
      const shop = await admin(page, ready());
      const form = path === GOAL;
      let answer = () => {};
      const late = new Promise<void>((resolve) => (answer = resolve));
      let answered = () => {};
      const done = new Promise<void>((resolve) => (answered = resolve));
      shop.answer = async (asked) => {
        if (!asked.startsWith("POST")) return undefined;
        await late;
        setTimeout(answered, 300);
        return { status: 201, json: form ? run(1) : prepared };
      };
      await page.goto(path);
      if (form) await describe(page).fill("Bigger button");
      await button(page, press).click();
      await expect.poll(() => shop.sent.length).toBe(1);
      await go(page);
      await expect(page).toHaveURL(/\/experiments$/);
      await main(page).getByRole("link", { name: "New test" }).first().click();
      await page.getByLabel("What version A is compared with").selectOption("ai");
      await describe(page).fill("Typed later");
      answer();
      await done;
      await expect(page).toHaveURL(/\/experiments\/new\?with=ai$/);
      await expect(describe(page)).toHaveValue("Typed later");
      expect(shop.sent.map((s) => s.shop)).toEqual([DEMO]);
    });
  }
}

test("a refusal and fresh lists keep what the merchant typed", async ({ page }) => {
  const shop = await admin(page, { runs: [run(1, { status: "running" })] });
  await page.goto(GOAL);
  await expect(button(page, "Prepare the new version")).toBeDisabled();
  await page.getByRole("radio", { name: "Something else" }).check();
  await describe(page).fill("Bigger button");
  shop.runs = [run(1)];
  await expect(button(page, "Prepare the new version")).toBeEnabled();
  shop.answer = async (path) => (path.startsWith("POST") ? quota : undefined);
  await button(page, "Prepare the new version").click();
  await expect(main(page).getByRole("alert").getByRole("link")).toHaveAttribute(
    "href",
    "/settings/ai",
  );
  await expect(describe(page)).toHaveValue("Bigger button");
  await expect(page.getByRole("radio", { name: "Something else" })).toBeChecked();
});

test("a lost answer still tells the form that AI is working", async ({ page }) => {
  const shop = await admin(page);
  shop.answer = async (path) => {
    if (!path.startsWith("POST")) return undefined;
    shop.runs = [run(1, { status: "running", revision_id: null, revision_number: null })];
    return "lost";
  };
  await page.goto(GOAL);
  await describe(page).fill("Bigger button");
  await button(page, "Prepare the new version").click();
  await expect(main(page).getByRole("alert")).toBeVisible();
  await expect(
    main(page).getByRole("link", { name: "Show what AI is working on" }),
  ).toHaveAttribute("href", comparison);
  await expect(button(page, "Prepare the new version")).toBeDisabled();
  await expect(describe(page)).toHaveValue("Bigger button");
  expect(shop.sent).toHaveLength(1);
});

const estimates = [
  [
    { buyers: 0, days: 56, weeks: null, fits: false, cookie_page_ready: true },
    /^We cannot say yet how long it would take/,
  ],
  [
    { buyers: 40, days: 56, weeks: 41, fits: false, cookie_page_ready: true },
    /in about 41 weeks, but every test ends after 8 weeks/,
  ],
] as const;
for (const [estimate, text] of estimates) {
  test(`the goal form says it before AI is used: ${estimate.buyers} buyers`, async ({ page }) => {
    await admin(page, { estimate });
    await page.goto(GOAL);
    await expect(main(page).getByText(text)).toBeVisible();
    await describe(page).fill("Bigger button");
    await expect(button(page, "Prepare the new version")).toBeEnabled();
  });
}

test("staff without the right see the versions and cannot start or use anything", async ({
  page,
}) => {
  await admin(page, { ...ready(), role: "staff" });
  await page.goto("/experiments");
  await expect(main(page).getByRole("link", { name: "Request 1" })).toBeVisible();
  await expect(main(page).getByRole("link", { name: "New test" })).toHaveCount(0);
  await main(page).getByRole("link", { name: "Request 1" }).click();
  await shows(page, "New version", 2, "/");
  for (const name of ["Use this version in the test", "Discard", "Continue from here"])
    await expect(button(page, name)).toHaveCount(0);
  await page.goto(GOAL);
  await expect(main(page).getByRole("textbox")).toHaveCount(0);
});

test("a shop without AI is told so", async ({ page }) => {
  await admin(page, { provider: "disabled" });
  await page.goto(GOAL);
  await expect(main(page).getByText(/^AI is switched off in this shop/)).toBeVisible();
  await expect(main(page).getByRole("textbox")).toHaveCount(0);
});

for (const [locale, form, group, tabs] of [
  ["en", "What should be different?", "Both versions", ["Current version", "New version"]],
  ["cs", "Co má být jinak?", "Obě verze", ["Současná verze", "Nová verze"]],
  ["sk", "Čo má byť inak?", "Obe verzie", ["Súčasná verzia", "Nová verzia"]],
] as const) {
  test(`a phone shows the two versions as tabs (${locale})`, async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 844 });
    await admin(page, ready(), locale);
    await page.goto("/experiments");
    await expect(main(page).getByRole("link", { name: "Request 1" })).toBeVisible();
    expect(await tooWide(page)).toEqual([]);
    await page.goto(GOAL);
    await expect(page.getByRole("textbox", { name: form })).toBeVisible();
    expect(await tooWide(page)).toEqual([]);
    await expectAccessible(page, `goal form, ${locale}`);

    await page.goto(comparison);
    const versions = both(page, group);
    const heading = versions.locator("iframe").contentFrame().getByRole("heading");
    await versions.getByRole("tab", { name: tabs[0] }).focus();
    await expect(heading).toHaveText("Version 1");
    await page.keyboard.press("ArrowRight");
    await expect(versions.getByRole("tab", { name: tabs[1] })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(heading).toHaveText("Version 2");
    await expect(versions.locator("iframe")).toHaveCount(1);
    await expect(versions.getByRole("radio")).toHaveCount(5);
    const cut = await versions
      .locator("label")
      .evaluateAll((labels) =>
        labels
          .filter((l) => l.scrollHeight > l.clientHeight || l.scrollWidth > l.clientWidth)
          .map((l) => l.textContent),
      );
    expect(cut, "switches with a cut label").toEqual([]);
    expect(await tooWide(page)).toEqual([]);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth),
    ).toBeLessThanOrEqual(0);
    await expectAccessible(page, `versions as tabs, ${locale}`);
  });
}

const lookTest = (more: Json = {}) => ({
  ...prepared,
  id: id("c", 2),
  name: "look",
  change: { kind: "look", tokens: { colors: { buy: "#7a1f1f" }, radius: { md: "2px" } } },
  ...more,
});
const LOOK = "/themes/look";
const TEST = "Test these changes";
const openDetails = (page: Page) => main(page).getByText("Details", { exact: true }).click();
const changes = (page: Page) =>
  main(page).getByRole("table", { name: "Colours, fonts and corners" });

test("typed colours become a test instead of going live", async ({ page }) => {
  const shop = await admin(page);
  shop.answer = async (path) => {
    if (path !== "POST /admin/v1/experiments") return undefined;
    shop.experiments = [lookTest()];
    return { status: 201, json: lookTest() };
  };
  await page.goto(LOOK);
  await expect(button(page, TEST)).toHaveAttribute("aria-disabled", "true");
  await page.getByRole("textbox", { name: "Buy button", exact: true }).fill("#7a1f1f");
  await page.getByLabel("Fields and small pictures").fill("2px");
  await button(page, TEST).click();
  await expect(page).toHaveURL(new RegExp(`/experiments/${id("c", 2)}$`));
  expect(shop.sent.filter((s) => !s.path.endsWith("/preview"))).toEqual([
    {
      path: "/admin/v1/experiments",
      shop: DEMO,
      body: {
        name: "look",
        change: {
          kind: "look",
          look: {
            revision_id: live.id,
            version: null,
            tokens: {
              colors: { buy: "#7a1f1f", card: "#ffffff" },
              fonts: { sans: "Georgia, serif" },
              radius: { md: "2px" },
            },
          },
        },
      },
    },
  ]);
  await expect(changes(page).getByRole("row")).toHaveText([
    /Value\s*Now\s*New/,
    /Buy button\s*#2448c9\s*#7a1f1f/,
    /Fields and small pictures\s*8px\s*2px/,
  ]);
  await expect(button(page, "Start the test")).toBeVisible();
  await expectAccessible(page, "a prepared test of a look");
});

test("a refused look stays on the page", async ({ page }) => {
  const shop = await admin(page);
  shop.answer = async (path) =>
    path === "POST /admin/v1/experiments"
      ? { status: 422, json: { status: 422, code: "unreadable_look", title: "x", detail: "x" } }
      : undefined;
  await page.goto(LOOK);
  const buy = page.getByRole("textbox", { name: "Buy button", exact: true });
  await buy.fill("#309900");
  await button(page, TEST).click();
  await expect(
    main(page).getByText("Some of these colours are hard to read together"),
  ).toBeVisible();
  await expect(buy).toHaveValue("#309900");
  await expect(page).toHaveURL(new RegExp(`${LOOK}$`));
});

test("a running look test can be ended with its look for everyone", async ({ page }) => {
  const running = lookTest({ status: "running", started_at: at(-60) });
  const shop = await admin(page, { experiments: [running] });
  shop.answer = async (path) => {
    if (!path.endsWith("/promote")) return undefined;
    shop.experiments = [
      lookTest({
        status: "stopped",
        stop_reason: "promoted",
        started_at: at(-60),
        stopped_at: at(0),
        promoted_at: at(0),
      }),
    ];
    return { status: 200, json: shop.experiments[0] ?? {} };
  };
  await page.goto(`/experiments/${running.id}`);
  await button(page, "More actions").click();
  await page.getByRole("menuitem", { name: "Use version B for everyone" }).click();
  const dialog = page.getByRole("dialog", { name: "Publish the new look for everyone?" });
  await expect(dialog).toContainText("This becomes the normal look of your shop.");
  await expect(dialog).toContainText(
    "You can take it back under Earlier versions on the page Colours, fonts and corners.",
  );
  await dialog.getByRole("button", { name: "Publish the new look for everyone" }).click();
  await openDetails(page);
  await expect(changes(page).getByRole("columnheader")).toHaveText(["Value", "New"]);
});

for (const [kind, look_test, title] of [
  ["look", true, "An A/B test of colours, fonts and corners is running"],
  ["theme", false, "An A/B test of the whole theme is running"],
] as const)
  test(`a running ${kind} test locks the look and leads to the test`, async ({ page }) => {
    const theme_test = { id: id("c", 2), name: "autumn", look_test };
    await admin(page, {
      experiments: [lookTest({ status: "running", started_at: at(-60) })],
      look: { ...liveLook(), theme_test },
    });
    await page.goto(LOOK);
    const note = page.getByRole("alert").filter({ hasText: title });
    await expect(note).toContainText("after the test autumn ends");
    await expect(page.getByRole("textbox", { name: "Buy button", exact: true })).toHaveAttribute(
      "readonly",
      "",
    );
    await expect(button(page, TEST)).toHaveAttribute("aria-disabled", "true");
    await note.getByRole("link", { name: "Open the test" }).press("Enter");
    await expect(page).toHaveURL(new RegExp(`/experiments/${id("c", 2)}$`));
  });

for (const [locale, name, send, frame] of [
  ["en", "Buy button", "Test these changes", "Preview"],
  ["cs", "Tlačítko pro nákup", "Vyzkoušet změny v A/B testu", "Náhled"],
  ["sk", "Tlačidlo na nákup", "Vyskúšať zmeny v A/B teste", "Náhľad"],
] as const)
  test(`a look goes into a test by keyboard on a phone: ${locale}`, async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 740 });
    const shop = await admin(page, {}, locale);
    const tokens = { colors: { buy: "#0b5d3b" }, radius: { md: "2px" } };
    const made = lookTest({ change: { kind: "look", tokens } });
    shop.answer = async (path) => {
      if (path !== "POST /admin/v1/experiments") return undefined;
      shop.experiments = [made];
      return { status: 201, json: made };
    };
    await page.goto(LOOK);
    const buy = page.getByRole("textbox", { name, exact: true });
    await buy.focus();
    await page.keyboard.press("ControlOrMeta+a");
    await page.keyboard.type("#0b5d3b");
    await expectAccessible(page, `the look page with a change, ${locale}`, {
      withoutFrame: frame,
    });
    expect(await tooWide(page)).toEqual([]);
    await tabTo(page, button(page, send));
    await page.keyboard.press("Enter");
    await expect(page).toHaveURL(new RegExp(`/experiments/${id("c", 2)}$`));
    await expect(main(page).getByRole("table")).toContainText("#0b5d3b");
    await expectAccessible(page, `a prepared test of a look, ${locale}`);
    expect(await tooWide(page)).toEqual([]);
  });

const heldTest = async (page: Page) => {
  const shop = await admin(page);
  let answer = () => {};
  const held = new Promise<void>((resolve) => {
    answer = resolve;
  });
  shop.answer = async (path) => {
    if (path !== "POST /admin/v1/experiments") return undefined;
    await held;
    shop.experiments = [lookTest()];
    return { status: 201, json: lookTest() };
  };
  await page.goto(LOOK);
  await page.getByRole("textbox", { name: "Buy button", exact: true }).fill("#7a1f1f");
  await button(page, TEST).press("Enter");
  await expect(button(page, TEST)).toHaveAttribute("aria-busy", "true");
  return async () => {
    const answered = page.waitForResponse(
      (r) => r.request().method() === "POST" && r.url().endsWith("/admin/v1/experiments"),
    );
    answer();
    await answered;
  };
};

test("a test made in one shop does not lead away from another", async ({ page }) => {
  const answer = await heldTest(page);
  await page.getByRole("button", { name: "Shop: Demo" }).click();
  await page.getByRole("menuitem", { name: "Other" }).click();
  await expect(page).toHaveURL("/");
  await openPage(page, "Analytics", "A/B tests");
  await answer();
  await page.waitForTimeout(500);
  await expect(page).toHaveURL(/\/experiments$/);
  await expect(page.getByText("Test prepared")).toHaveCount(0);

  await page.getByRole("button", { name: "Shop: Other" }).click();
  await page.getByRole("menuitem", { name: "Demo" }).click();
  await openPage(page, "Analytics", "A/B tests");
  await expect(
    main(page).getByRole("link", { name: /^Colours, fonts and corners, / }),
  ).toBeVisible();
});

test("a test does not lead away from another page of the same shop", async ({ page }) => {
  const answer = await heldTest(page);
  await openPage(page, "Analytics", "A/B tests");
  await answer();
  await expect(
    main(page).getByRole("link", { name: /^Colours, fonts and corners, / }),
  ).toBeVisible();
  await expect(page).toHaveURL(/\/experiments$/);
});

test("the values are closed while their test is being made", async ({ page }) => {
  const answer = await heldTest(page);
  const corner = page.getByLabel("Fields and small pictures");
  await expect(corner).not.toBeEditable();
  await expect(page.getByRole("textbox", { name: "Buy button", exact: true })).not.toBeEditable();
  await expect(page.getByLabel("Other text")).toBeDisabled();
  await expect(button(page, TEST)).toBeFocused();
  await expectAccessible(page, "a look while its test is being made", { withoutFrame: "Preview" });
  await answer();
  await expect(page).toHaveURL(new RegExp(`/experiments/${id("c", 2)}$`));
});

test("an old test says when the live look already has its values", async ({ page }) => {
  const look = {
    ...liveLook(),
    tokens: { colors: { buy: "#7a1f1f" }, fonts: {}, radius: { md: "8px" } },
  };
  const experiments = [
    lookTest({
      status: "stopped",
      stop_reason: "manual",
      started_at: at(-60),
      stopped_at: at(-30),
    }),
  ];
  const shop = await admin(page, { experiments, look });
  await page.goto(`/experiments/${id("c", 2)}`);
  await openDetails(page);
  await expect(changes(page).getByRole("row", { name: /Fields and small/ })).toContainText("8px");
  await expect(main(page).getByText("Both versions look the same")).toHaveCount(0);

  shop.look = { ...look, tokens: { ...look.tokens, radius: { md: "2px" } } };
  await page.reload();
  await openDetails(page);
  await expect(main(page).getByText("Both versions look the same")).toBeVisible();
});

test("a test says when the live theme has none of its values left", async ({ page }) => {
  const SAME = "Both versions look the same";
  const shop = await admin(page, {
    experiments: [lookTest({ status: "running", started_at: at(-60) })],
    look: liveLook({ accent: "#111111" }),
  });
  await page.goto(`/experiments/${id("c", 2)}`);
  await openDetails(page);
  await expect(changes(page).getByRole("row", { name: /Buy button/ })).toContainText(
    "not in this version",
  );
  await expect(main(page).getByText(SAME)).toHaveCount(0);

  shop.look = {
    ...liveLook({ accent: "#111111" }),
    tokens: { colors: { accent: "#111111" }, fonts: {}, radius: {} },
  };
  await page.reload();
  await openDetails(page);
  await expect(main(page).getByText(SAME)).toBeVisible();
});
