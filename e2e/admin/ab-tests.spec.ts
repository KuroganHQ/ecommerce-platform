import { expect, type Page, test } from "@playwright/test";
import { admin, at, id, type Json, live, type Shop, version } from "./mock-shop.ts";
import { expectAccessible, tooWide } from "./support.ts";

const DAY = 24 * 60;
const TEST = id("c", 1);
const main = (page: Page) => page.getByRole("main");
const button = (page: Page, name: string) => main(page).getByRole("button", { name, exact: true });
const side = (page: Page, name: string | RegExp) => main(page).getByRole("region", { name });
const more = async (page: Page, name: string) => {
  await button(page, "More actions").click();
  await page.getByRole("menuitem", { name, exact: true }).click();
};

const experiment = (more: Json = {}): Json => ({
  id: TEST,
  name: "banner",
  version: 1,
  status: "running",
  stop_reason: null,
  promoted_at: null,
  change: { kind: "hero", hero: { title: { cs: "Trička, která drží tvar" } } },
  created_at: at(-21 * DAY),
  started_at: at(-20 * DAY),
  stopped_at: null,
  ...more,
});
const arm = (subjects: number, converters: number, p_best: number): Json => ({
  assigned: subjects + 700,
  subjects,
  converters,
  conversion_rate: subjects ? converters / subjects : null,
  p_best,
  expected_loss: 0.0004,
});
const readout = (state: Json, more: Json = {}): Json => ({
  as_of: at(-600),
  decides_from: at(2 * DAY),
  final: false,
  min_converters: 100,
  state,
  control: arm(1812, 38, 0.02),
  variant: arm(1795, 61, 0.98),
  ...more,
});
const ended = (stop_reason: string, more: Json = {}) =>
  experiment({ status: "stopped", stop_reason, stopped_at: at(-DAY), ...more });
const shop = (test: Json, numbers: Json | null, more: Partial<Shop> = {}): Partial<Shop> => ({
  experiments: [test],
  details: { [String(test.id)]: { readout: numbers } },
  ...more,
});

const COLLECTING = (need: string) => ({ state: "collecting", need });
const WINNER = (winner: string) => ({ state: "winner", arm: winner });
const SAME = { state: "no_difference", basis: "equivalent" };
const USE_B = "Use version B for everyone";
const KEEP_A = "End the test and keep version A";
const AGAIN = "Prepare another test";

const states: [string, Json, Json, string | RegExp, string | undefined, string | undefined][] = [
  ["time", experiment(), COLLECTING("time"), "It is too early for a result", undefined, undefined],
  [
    "buyers",
    experiment(),
    COLLECTING("converters"),
    "Too few people have bought so far",
    undefined,
    undefined,
  ],
  [
    "evidence",
    experiment(),
    COLLECTING("evidence"),
    "It is not clear yet which version sells better",
    undefined,
    undefined,
  ],
  ["b wins", experiment(), WINNER("variant"), "Version B sells better", USE_B, "B, new version"],
  [
    "a wins",
    experiment(),
    WINNER("control"),
    "Version B sells worse",
    KEEP_A,
    "A, current version",
  ],
  ["same", experiment(), SAME, "Both versions sell the same", KEEP_A, undefined],
  [
    "counting",
    ended("manual"),
    COLLECTING("converters"),
    "The test has ended, we are counting the last purchases",
    undefined,
    undefined,
  ],
  [
    "harm",
    ended("harm"),
    COLLECTING("evidence"),
    "Version B looked like it was selling worse, so we stopped the test to be safe",
    AGAIN,
    undefined,
  ],
  ["harm, a won", ended("harm"), WINNER("control"), "Version B sold worse", AGAIN, "Version A"],
  ["srm", ended("srm"), COLLECTING("evidence"), "The result cannot be trusted", AGAIN, undefined],
  [
    "used",
    ended("promoted", { promoted_at: at(-DAY) }),
    WINNER("variant"),
    /^You put version B in the shop on /,
    AGAIN,
    undefined,
  ],
];

for (const [name, test_, state, sentence, step, better] of states)
  test(`one sentence and one next step: ${name}`, async ({ page }) => {
    await admin(page, shop(test_, readout(state)));
    await page.goto(`/experiments/${TEST}`);
    await expect(main(page).getByText(sentence, { exact: true })).toBeVisible();
    for (const offered of [USE_B, KEEP_A, AGAIN])
      await expect(
        button(page, offered).or(main(page).getByRole("link", { name: offered, exact: true })),
      ).toHaveCount(offered === step ? 1 : 0);
    const badge = /^(Sells|Sold) better$/;
    await expect(main(page).getByText(badge)).toHaveCount(better ? 1 : 0);
    if (better)
      await expect(side(page, better).getByText(badge)).toHaveText(
        test_.status === "stopped" ? "Sold better" : "Sells better",
      );
    await expect(main(page).getByText("3.4%").first()).toBeVisible();
    await expect(main(page).getByText("of visitors bought (61 of 1,795)")).toBeVisible();
    await expect(main(page).getByText("Chance to be the better one")).toBeHidden();
    await expectAccessible(page, `the verdict: ${name}`);
  });

test("both versions show what they change", async ({ page }) => {
  const heading = (name: string) =>
    side(page, name).locator("iframe").contentFrame().getByRole("heading");
  const mocked = await admin(page, shop(experiment(), readout(COLLECTING("time"))));
  await page.goto(`/experiments/${TEST}`);
  await expect(heading("A, current version")).toHaveText("Version 1");
  await expect(heading("B, new version")).toHaveText("Trička, která drží tvar");

  mocked.versions = [version(2), live];
  mocked.experiments = [
    experiment({ change: { kind: "theme", revision_id: id("a", 2), revision_number: 2 } }),
  ];
  await page.reload();
  await expect(heading("A, current version")).toHaveText("Version 1");
  await expect(heading("B, new version")).toHaveText("Version 2");

  mocked.experiments = [
    experiment({ change: { kind: "look", tokens: { colors: { buy: "#7a1f1f" } } } }),
  ];
  await page.reload();
  await expect(heading("B, new version")).toHaveText("Version 1");
  await expect
    .poll(() =>
      side(page, "B, new version")
        .locator("iframe")
        .contentFrame()
        .locator("html")
        .evaluate((el) => el.style.getPropertyValue("--color-buy")),
    )
    .toBe("#7a1f1f");
});

test("a tested home page is a picture only while the draft still is that page", async ({
  page,
}) => {
  const page_ = { hero: { title: { cs: "Léto" } }, sections: [] };
  const mocked = await admin(
    page,
    shop(experiment({ change: { kind: "home", ...page_ } }), readout(COLLECTING("time"))),
  );
  mocked.home = {
    ...mocked.home,
    revision: { live: null, draft: id("c", 7) },
    draft: { id: id("c", 7), live_changed: false, ...page_ },
  };
  await page.goto(`/experiments/${TEST}`);
  const b = side(page, "B, new version");
  await expect(b.locator("iframe").contentFrame().getByRole("heading")).toHaveText("Version 100");

  mocked.home = {
    ...mocked.home,
    draft: { id: id("c", 6), live_changed: false, hero: { title: { cs: "Zima" } }, sections: [] },
  };
  await page.reload();
  await expect(b.getByText(/There is no picture of this version any more/)).toBeVisible();
  await expect(b.locator("iframe")).toHaveCount(0);
});

const NOT_KEPT = "We do not keep this version, so there is no picture of it.";

test("a finished test shows only the pictures of versions that are kept", async ({ page }) => {
  const tested = { hero: { title: { cs: "Léto" } }, sections: [] };
  const theme = { kind: "theme", revision_id: id("a", 2), revision_number: 2 };
  const put = { promoted_at: at(-DAY) };
  const mocked = await admin(page, shop(ended("manual"), readout(SAME)));
  mocked.versions = [version(2), live];
  const [a, b] = [side(page, "Version A"), side(page, "Version B")];
  for (const more of [{}, put, { change: { kind: "look", tokens: {} } }]) {
    mocked.experiments = [ended("manual", more)];
    await page.goto(`/experiments/${TEST}`);
    await expect(a.getByText(NOT_KEPT)).toBeVisible();
    await expect(b.getByText(NOT_KEPT)).toBeVisible();
    await expect(main(page).locator("iframe")).toHaveCount(0);
  }
  await expectAccessible(page, "a finished test without pictures");
  for (const more of [{}, put]) {
    mocked.experiments = [ended("manual", { change: theme, ...more })];
    await page.reload();
    await expect(b.locator("iframe").contentFrame().getByRole("heading")).toHaveText("Version 2");
    await expect(a.getByText(NOT_KEPT)).toBeVisible();
  }
  await page.route(`**/revisions/${theme.revision_id}/preview`, (route) =>
    route.fulfill({
      headers: { "access-control-allow-origin": "*" },
      status: 409,
      contentType: "application/problem+json",
      body: JSON.stringify({ status: 409, code: "not_built" }),
    }),
  );
  await page.reload();
  await expect(b.getByText(NOT_KEPT)).toBeVisible();
  mocked.experiments = [ended("manual", { change: { kind: "home", ...tested } })];
  mocked.home = { ...mocked.home, draft: { id: id("c", 7), live_changed: false, ...tested } };
  await page.reload();
  await expect(b.locator("iframe").contentFrame().getByRole("heading")).toHaveText("Version 100");
  mocked.home = { ...mocked.home, draft: null };
  await page.reload();
  await expect(b.getByText(NOT_KEPT)).toBeVisible();
  await expect(a.getByText(NOT_KEPT)).toBeVisible();
});

test("every test has a name of its own in the list and on its page", async ({ page }) => {
  const [first, second] = [at(-50 * DAY), at(-40 * DAY)];
  const on = (iso: string) =>
    new Intl.DateTimeFormat("en", { dateStyle: "medium", timeStyle: "short" }).format(
      new Date(iso),
    );
  const home = { kind: "home", hero: {}, sections: [] };
  const look = { kind: "look", tokens: {} };
  const named: [Json, string][] = [
    [{ change: { kind: "hero", hero: { title: { cs: "Léto" } } } }, "Text “Léto”"],
    [{ change: { kind: "hero", hero: { cta: { cs: "Koupit" } } } }, "Text “Koupit”"],
    [{ change: { kind: "theme", revision_id: id("a", 2), revision_number: 2 } }, "Theme version 2"],
    [{ change: home, name: "home", created_at: first }, `Home page, ${on(first)}`],
    [{ change: home, name: "home", created_at: second }, `Home page, ${on(second)}`],
    [{ change: home, name: "xmas" }, "Home page, xmas"],
    [{ change: look, name: "look", created_at: first }, `Colours, fonts and corners, ${on(first)}`],
  ];
  const tests = named.map(([more], n) =>
    n < 2
      ? experiment({ status: "draft", started_at: null, ...more, id: id("c", n + 2) })
      : ended("manual", { ...more, id: id("c", n + 2) }),
  );
  const mocked = await admin(page, {
    experiments: [experiment(), ...tests],
    details: Object.fromEntries(
      [experiment(), ...tests].map((e) => [String(e.id), { readout: readout(SAME) }]),
    ),
  });
  await page.goto("/experiments");
  await expect(main(page).getByRole("heading", { level: 2 }).first()).toHaveText(
    "Text “Trička, která drží tvar”",
  );
  const list = main(page).getByRole("listitem").getByRole("link");
  await expect(list).toHaveText(named.map(([, name]) => name));
  for (const [n, [, name]] of named.entries()) {
    await page.goto(`/experiments/${mocked.experiments[n + 1]?.id}`);
    await expect(page.getByRole("heading", { level: 1 })).toHaveText(name);
  }
});

test("the list and a prepared test say who takes part", async ({ page }) => {
  const consent =
    /Only visitors who agreed to statistics in the cookie bar take part\. Everyone else sees version A\./;
  await admin(page, shop(experiment({ status: "draft", started_at: null }), null));
  await page.goto("/experiments");
  await expect(
    main(page).getByText(/Of the visitors who agreed to statistics, half see one version/),
  ).toBeVisible();
  await page.goto(`/experiments/${TEST}`);
  await expect(main(page).getByText(consent)).toBeVisible();
});

test("using B before a result says that there is none", async ({ page }) => {
  const mocked = await admin(page, shop(experiment(), readout(COLLECTING("time"))));
  mocked.answer = async (path) => {
    if (!path.endsWith("/promote")) return undefined;
    mocked.experiments = [ended("promoted", { promoted_at: at(0), stopped_at: at(0) })];
    return { status: 200, json: mocked.experiments[0] ?? {} };
  };
  await page.goto(`/experiments/${TEST}`);
  await more(page, USE_B);
  const dialog = page.getByRole("dialog", { name: "Publish the new text for everyone?" });
  await expect(dialog).toContainText("It is too early for a result.");
  await expect(dialog).toContainText("There is no result yet and the test ends.");
  await dialog.getByRole("button", { name: "Publish the new text for everyone" }).click();
  await expect(main(page).getByText(/^You put version B in the shop on /)).toBeVisible();
});

test("keeping A ends the test after a question", async ({ page }) => {
  const mocked = await admin(page, shop(experiment(), readout(WINNER("control"))));
  mocked.answer = async (path) => {
    if (!path.endsWith("/stop")) return undefined;
    mocked.experiments = [ended("manual")];
    return { status: 200, json: {} };
  };
  await page.goto(`/experiments/${TEST}`);
  await button(page, KEEP_A).press("Enter");
  const dialog = page.getByRole("dialog", { name: "End the test?" });
  await dialog.getByRole("button", { name: "End the test" }).click();
  await expect(main(page).getByText("Version B sold worse", { exact: true })).toBeVisible();
});

test("the details keep every number", async ({ page }) => {
  await admin(page, shop(experiment(), readout(COLLECTING("evidence"))));
  await page.goto(`/experiments/${TEST}`);
  await main(page).getByText("Details", { exact: true }).click();
  await expect(main(page).getByRole("table").first().getByRole("row")).toHaveText([
    /Number\s*Version A\s*Version B/,
    /Visitors so far\s*2,512\s*2,495/,
    /Counted visitors\s*1,812\s*1,795/,
    /Bought something\s*38\s*61/,
    /Share who bought\s*2\.1%\s*3\.4%/,
    /Chance to be the better one\s*2%\s*98%/,
  ]);
  await expect(main(page).getByText(/^Estimated risk if you publish now/)).toBeVisible();
  await expect(main(page).getByText(/How we count it/)).toBeVisible();
  await expect(main(page).getByRole("table").last()).toContainText("Trička, která drží tvar");
  await expect(main(page).getByText("Internal name: banner, round 1")).toBeVisible();
  await expectAccessible(page, "the details of a test");
});

const history = (): Partial<Shop> => {
  const past = [2, 3, 4, 5, 6, 7, 8].map((n) =>
    ended(n === 3 ? "promoted" : "manual", {
      id: id("c", n),
      stopped_at: at(-n * 10 * DAY),
      promoted_at: n === 3 ? at(-30 * DAY) : null,
      change:
        n === 2
          ? { kind: "theme", revision_id: live.id, revision_number: 1 }
          : { kind: "home", hero: {}, sections: [] },
    }),
  );
  return {
    experiments: [
      experiment({ id: id("c", 9), status: "draft", started_at: null }),
      experiment(),
      ...past,
    ],
    details: Object.fromEntries([
      [TEST, { readout: readout(WINNER("variant")) }],
      ...past.map((e) => [
        String(e.id),
        {
          readout: readout(
            e.promoted_at ? WINNER("variant") : { state: "no_difference", basis: "ended" },
            { final: true },
          ),
        },
      ]),
    ]),
  };
};

test("the list has the running test on top and says what the others have shown", async ({
  page,
}) => {
  await admin(page, history());
  await page.goto("/experiments");
  await expect(main(page).getByRole("heading", { level: 2 })).toHaveText([
    "Text “Trička, která drží tvar”",
    "Prepared tests",
    "What the tests have shown",
  ]);
  await expect(button(page, USE_B)).toBeVisible();
  const past = side(page, "What the tests have shown").getByRole("listitem");
  await expect(past).toHaveCount(5);
  await expect(past.nth(0)).toContainText("Theme version 1");
  await expect(past.nth(0)).toContainText("There was no clear difference");
  await expect(past.nth(0)).toContainText("Version A stayed in the shop.");
  await expect(past.nth(1)).toContainText("Version B sold better");
  await expect(past.nth(1)).toContainText(/You put version B in the shop on \w+ \d+, \d+\./);
  await expectAccessible(page, "the list of tests");
  await button(page, "Load more").click();
  await expect(past).toHaveCount(7);
  await past.nth(0).getByRole("link").click();
  await expect(page).toHaveURL(new RegExp(`/experiments/${id("c", 2)}$`));
});

for (const [locale, details, title] of [
  ["en", "Details", "A/B tests"],
  ["cs", "Podrobnosti", "A/B testy"],
  ["sk", "Podrobnosti", "A/B testy"],
] as const)
  test(`a phone shows the versions under each other: ${locale}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await admin(page, history(), locale);
    await page.goto("/experiments");
    await expect(page.getByRole("heading", { level: 1, name: title })).toBeVisible();
    const frames = main(page).locator("iframe");
    await expect(frames.first()).toBeAttached();
    expect(await tooWide(page)).toEqual([]);
    await expectAccessible(page, `tests on a phone, ${locale}`);
    await page.goto(`/experiments/${TEST}`);
    await main(page).getByText(details, { exact: true }).click();
    await expect(frames).toHaveCount(2);
    const boxes = await Promise.all((await frames.all()).map((f) => f.boundingBox()));
    expect(boxes[1]?.x).toBe(boxes[0]?.x);
    expect(boxes[1]?.y).toBeGreaterThan(boxes[0]?.y ?? 0);
    expect(await tooWide(page)).toEqual([]);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth),
    ).toBeLessThanOrEqual(0);
    await expectAccessible(page, `a test on a phone, ${locale}`);
  });
