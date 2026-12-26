import { randomUUID } from "node:crypto";
import { expect, type Page, test } from "@playwright/test";
import {
  enqueueJob,
  eventually,
  expectAccessible,
  screenshot,
  signInOwner,
  sql,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const DEMO = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";
const MARKET = `(SELECT id FROM markets WHERE tenant_id = ${DEMO} AND is_default)`;
const SESSION = "0197a8a0-0000-7000-8000-0000000e2e38";
const ANON = "e2e38e2e38e2e38e2e38e2e38e2e38e2";
const RECENT = "current_date - 3";
const BASELINE = "current_date - 12";
const BEFORE = "current_date - 27";
const AFTER = "current_date - 10";
const LATER = "current_date - 2";
const SEARCH = "e2e zero kabelka";
const MARK = "e2e:insights";
const OTHER = "e2e-insights-other";
const EXPERIMENTS = `tenant_id = ${DEMO} AND (name = '${OTHER}' OR theme_revision_id IN
  (SELECT id FROM theme_revisions WHERE tenant_id = ${DEMO} AND created_by = '${MARK}'))`;
const COOKIES = `tenant_id = ${DEMO} AND legal_type = 'cookies' AND status = 'published'`;
const SLOW = "Blog: reacts slowly";
const DROP = "Fewer visitors add a product to the cart";
const COVERS_EXPERIMENTS = "2026-10-16";
const FUNNEL = [
  "sessions",
  "funnel.view_item",
  "funnel.add_to_cart",
  "funnel.begin_checkout",
  "funnel.purchase",
];

let weak = "";
let strong = "";
let weakName = "";
let runsBefore = "";
let cookieVersion: string | undefined;

const weakHeading = () => `${weakName}: rarely added to the cart`;

const day = (offset: number) =>
  new Intl.DateTimeFormat("en", { dateStyle: "medium", timeZone: "UTC" }).format(
    new Date(Date.now() - offset * 86_400_000),
  );

function cleanUp(): void {
  sql(`UPDATE ai_settings SET insights = false WHERE tenant_id = ${DEMO}`);
  sql(`DELETE FROM experiment_assignments WHERE tenant_id = ${DEMO}
         AND experiment_id IN (SELECT id FROM experiments WHERE ${EXPERIMENTS});
       DELETE FROM experiments WHERE ${EXPERIMENTS}`);
  if (cookieVersion !== undefined)
    sql(
      `UPDATE pages SET legal_template_version = NULLIF('${cookieVersion}', '') WHERE ${COOKIES}`,
    );
  sql(`UPDATE ai_theme_runs SET revision_id = NULL WHERE tenant_id = ${DEMO} AND created_by = '${MARK}';
       DELETE FROM theme_revisions WHERE tenant_id = ${DEMO} AND created_by = '${MARK}';
       DELETE FROM ai_theme_runs WHERE tenant_id = ${DEMO} AND created_by = '${MARK}'`);
  sql(`DELETE FROM insight_signals WHERE tenant_id = ${DEMO}
       AND (kind, subject) IN (('slow_page', 'blog:INP'), ('funnel_drop', 'view_item_to_add_to_cart'),
                               ('low_add_to_cart', '${weak}'), ('low_add_to_cart', '${strong}'),
                               ('zero_result_search', '${SEARCH}'))`);
  sql(`DELETE FROM search_zero_results WHERE tenant_id = ${DEMO} AND query = '${SEARCH}'`);
  sql(`DELETE FROM daily_metrics WHERE tenant_id = ${DEMO} AND market_id = ${MARKET}
       AND ((date IN (${RECENT}, ${LATER}, ${BASELINE}) AND dims = '{}'
             AND metric IN (${FUNNEL.map((m) => `'${m}'`).join(", ")}))
         OR (date IN (${RECENT}, ${BEFORE}, ${AFTER})
             AND dims->>'product_id' IN ('${weak}', '${strong}')))`);
  sql(`DELETE FROM events WHERE tenant_id = ${DEMO} AND session_id = '${SESSION}'`);
  sql(`DELETE FROM analytics_counters WHERE tenant_id = ${DEMO} AND market_id = ${MARKET}
       AND day = ${RECENT} AND template = 'blog'`);
}

function funnel(date: string, values: number[]): void {
  const rows = FUNNEL.map(
    (m, i) => `(${DEMO}, ${date}, ${MARKET}, '${m}', '{}'::jsonb, ${values[i]})`,
  );
  sql(`INSERT INTO daily_metrics (tenant_id, date, market_id, metric, dims, value)
       VALUES ${rows.join(", ")}`);
}

function productViews(product: string, views: number, adds: number, date = RECENT): void {
  sql(`INSERT INTO daily_metrics (tenant_id, date, market_id, metric, dims, value)
       SELECT ${DEMO}, ${date}, ${MARKET}, m, jsonb_build_object('product_id', '${product}'), v
       FROM (VALUES ('product.views', ${views}), ('product.add_to_carts', ${adds})) x(m, v)`);
}

async function setInsightsSwitch(admin: Page): Promise<void> {
  await admin.goto("/settings/ai");
  const card = admin.getByRole("region", { name: "AI on the shop" });
  const box = card.getByRole("switch", { name: "Possible causes of insights" });
  await expect(box).not.toBeChecked();
  await expect(
    card.getByText(/They appear after the next nightly run, not right away\./),
  ).toBeVisible();
  const put = admin.waitForRequest(
    (r) => r.method() === "PUT" && r.url().endsWith("/admin/v1/ai/settings"),
  );
  // Kobalte checkboxes: the visually hidden input is toggled through its label.
  await card.locator("label").filter({ hasText: "Possible causes of insights" }).click();
  expect((await put).postDataJSON(), "only the toggled switch is sent").toEqual({ insights: true });
  await expect(admin.getByText("Changes saved").last()).toBeVisible();
  await expect(box).toBeChecked();
  expect(sql(`SELECT insights FROM ai_settings WHERE tenant_id = ${DEMO}`)).toBe("t");
}

test.beforeAll(() => {
  [weak = "", strong = ""] = sql(
    `SELECT id FROM products WHERE tenant_id = ${DEMO} ORDER BY created_at, id LIMIT 2`,
  ).split("\n");
  weakName = sql(`SELECT name FROM product_translations
    WHERE tenant_id = ${DEMO} AND product_id = '${weak}'
    ORDER BY (locale = (SELECT default_locale FROM markets WHERE tenant_id = ${DEMO} AND is_default))
             DESC NULLS LAST, locale LIMIT 1`);
  cleanUp();
  funnel(RECENT, [20_000, 10_000, 600, 300, 150]);
  funnel(BASELINE, [60_000, 30_000, 3_000, 1_500, 750]);
  productViews(weak, 4_000, 40);
  productViews(strong, 6_000, 600);
  sql(`INSERT INTO events (id, tenant_id, at, type, anon_id, session_id, market_id, props)
       SELECT gen_random_uuid(), ${DEMO}, (${RECENT}) + time '12:00', 'web_vitals', '${ANON}',
              '${SESSION}', ${MARKET},
              jsonb_build_object('template', 'blog', 'name', 'INP', 'value', 400.0)
       FROM generate_series(1, 1000)`);
  sql(`INSERT INTO analytics_counters (tenant_id, market_id, day, template, requests)
       VALUES (${DEMO}, ${MARKET}, ${RECENT}, 'blog', 100000)`);
  sql(`INSERT INTO search_zero_results (tenant_id, day, locale, query, count)
       VALUES (${DEMO}, current_date - 5, 'cs', '${SEARCH}', 7),
              (${DEMO}, current_date - 1, 'en', '${SEARCH}', 5)`);
  runsBefore = sql(`SELECT count(*) FROM ai_theme_runs WHERE tenant_id = ${DEMO}`);
});

test.afterAll(() => {
  cleanUp();
});

test("detected insights are ranked, labelled, handed to the theme editor and dismissed", async ({
  browser,
}) => {
  test.setTimeout(180_000);
  const admin = await signInOwner(browser);
  await setInsightsSwitch(admin);

  const yesterday = new Date(Date.now() - 86_400_000).toISOString().slice(0, 10);
  const job = enqueueJob("insights.run", DEMO, { day: yesterday });
  await eventually(() => sql(`SELECT status FROM queue.jobs WHERE id = ${job}`) === "done", 90_000);

  await admin.setViewportSize({ width: 390, height: 844 });
  await admin.goto("/insights");
  await expect(admin.getByRole("heading", { level: 1, name: "Insights" })).toBeVisible();
  const list = admin.getByRole("list", { name: "Insights" });
  const slow = list.getByRole("region", { name: SLOW });
  const drop = list.getByRole("region", { name: DROP });
  const product = list.getByRole("region", { name: weakHeading(), exact: true });
  const search = list.getByRole("region", {
    name: `“${SEARCH}” is searched for but not found`,
    exact: true,
  });

  const headings = await list.getByRole("heading", { level: 2 }).allTextContents();
  expect(headings.filter((h) => [SLOW, DROP, weakHeading()].includes(h))).toEqual([
    SLOW,
    DROP,
    weakHeading(),
  ]);

  await expect(
    slow.getByText(
      "For a quarter of visitors the page takes longer than 400 ms to react to a tap. Good is up to 200 ms (1,000 measurements in the last 14 days).",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(slow.getByText("Affects about 2,500 visits a week", { exact: true })).toBeVisible();
  await expect(slow.getByText(`Since ${day(1)}`, { exact: true })).toBeVisible();
  await expect(
    drop.getByText(
      "Fell to 6% in the last 7 days, from 10% in the 21 days before (600 of 10,000 against 3,000 of 30,000).",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(drop.getByText("Affects about 400 visits a week", { exact: true })).toBeVisible();
  const weekBefore = new Date(Date.parse(yesterday) - 6 * 86_400_000).toISOString().slice(0, 10);
  await expect(
    drop.getByRole("link", { name: "Show “From a visit to a purchase” in Reports" }),
  ).toHaveAttribute("href", `/analytics?from=${weekBefore}&to=${yesterday}#funnel`);
  await expect(product.getByRole("link", { name: "Open the product" })).toHaveAttribute(
    "href",
    `/products/${weak}`,
  );
  await expect(
    product.getByText(
      "Added to cart on 1% of views in the last 14 days, against 6.4% across the shop (40 of 4,000 views).",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(product.getByText("Affects about 108 visits a week", { exact: true })).toBeVisible();
  await expect(search.getByRole("heading", { level: 2 })).toHaveText(
    `“${SEARCH}” is searched for but not found`,
  );
  await expect(
    search.getByText(
      "12 searches in the last 14 days found no products (all languages together).",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(search.getByText("Affects about 6 visits a week", { exact: true })).toBeVisible();
  await expect(product.getByRole("link", { name: weakName })).toHaveAttribute(
    "href",
    `/products/${weak}`,
  );

  const draft =
    "Make the blog template lighter with smaller images and fewer blocks above the fold.";
  const ai = slow.getByRole("region", { name: "Possible cause" });
  await expect(ai.getByText("AI-generated", { exact: true })).toBeVisible();
  await expect(
    ai.getByText("Demo AI: the blog pages are slow, INP p75 400.0 against a good bound of 200.0.", {
      exact: true,
    }),
  ).toBeVisible();
  await expect(ai.locator("blockquote")).toHaveText(draft);
  await expect(
    ai.getByText(`Written on ${day(0)} by the AI model fake`, { exact: true }),
  ).toBeVisible();
  await expectAccessible(admin, "insights (phone)");
  await screenshot(admin, "insights-phone");
  await search.scrollIntoViewIfNeeded();
  await screenshot(admin, "insights-search-phone");

  await admin.setViewportSize({ width: 1280, height: 900 });
  await slow.scrollIntoViewIfNeeded();
  await expect(slow).toBeVisible();
  await expectAccessible(admin, "insights (desktop)");
  await screenshot(admin, "insights-desktop");
  await search.scrollIntoViewIfNeeded();
  await screenshot(admin, "insights-search-desktop");

  const starts: unknown[] = [];
  await admin.route("**/admin/v1/themes/ai-runs", (route) => {
    if (route.request().method() !== "POST") return route.fallback();
    const body = route.request().postDataJSON() as { prompt: string };
    starts.push(body);
    const now = new Date().toISOString();
    return route.fulfill({
      status: 202,
      json: {
        id: randomUUID(),
        base_revision_id: randomUUID(),
        prompt: body.prompt,
        status: "queued",
        cancel_requested: false,
        turns: 0,
        checks_run: 0,
        tokens: 0,
        cost_micros: 0,
        created_by: "owner@lnen.example",
        created_at: now,
        updated_at: now,
      },
    });
  });
  const slowId = sql(`SELECT id FROM insight_signals WHERE tenant_id = ${DEMO}
                      AND kind = 'slow_page' AND subject = 'blog:INP'`);

  await slow.getByRole("button", { name: "Open the suggestion in Theme" }).click();
  await expect(admin).toHaveURL(/\/themes$/);
  const editor = admin.getByRole("region", { name: /Change with AI/ });
  const prompt = editor.getByRole("textbox", { name: "What should change?" });
  await expect(prompt).toHaveValue(draft);
  await expect(prompt).toBeFocused();
  await editor.getByRole("button", { name: "Prepare the change" }).click();
  await expect(prompt).toHaveValue("");
  expect(starts, "the run carries the insight it came from").toEqual([
    { prompt: draft, insight_id: slowId },
  ]);

  await prompt.fill("Make the header sticky.");
  await editor.getByRole("button", { name: "Prepare the change" }).click();
  await expect(prompt).toHaveValue("");
  expect(starts[1], "a later manual run is not linked").toEqual({
    prompt: "Make the header sticky.",
  });
  await admin.reload();
  await expect(prompt, "a reload does not restore the insight's draft").toHaveValue("");
  expect(sql(`SELECT count(*) FROM ai_theme_runs WHERE tenant_id = ${DEMO}`)).toBe(runsBefore);

  await admin.goBack();
  await drop.getByRole("button", { name: "Hide" }).click();
  await expect(admin.getByText("Insight hidden").last()).toBeVisible();
  await expect(drop).toHaveCount(0);
  await admin.reload();
  await expect(slow).toBeVisible();
  await expect(drop).toHaveCount(0);
  expect(
    sql(`SELECT status FROM insight_signals WHERE tenant_id = ${DEMO}
         AND kind = 'funnel_drop' AND subject = 'view_item_to_add_to_cart'`),
  ).toBe("dismissed");

  funnel(LATER, [20_000, 10_000, 600, 300, 150]);
  const today = new Date().toISOString().slice(0, 10);
  const rerun = enqueueJob("insights.run", DEMO, { day: today });
  await eventually(
    () => sql(`SELECT status FROM queue.jobs WHERE id = ${rerun}`) === "done",
    90_000,
  );
  await admin.reload();
  await expect(drop).toBeVisible();
  await expect(drop.getByText("Affects about 800 visits a week", { exact: true })).toBeVisible();
  await expect(drop.getByText("Came back", { exact: true })).toBeVisible();
  await expect(
    drop.getByText(`You hid it at about 400 visits a week. Back since ${day(0)}.`, { exact: true }),
  ).toBeVisible();
  await drop.scrollIntoViewIfNeeded();
  await expectAccessible(admin, "reopened insight (desktop)");
  await screenshot(admin, "insights-reopened-desktop");
  await admin.setViewportSize({ width: 390, height: 844 });
  await drop.scrollIntoViewIfNeeded();
  await expectAccessible(admin, "reopened insight (phone)");
  await screenshot(admin, "insights-reopened-phone");

  await admin.context().close();
});

test("a published theme change shows the weeks before and after", async ({ browser }) => {
  const signal = `(SELECT id FROM insight_signals WHERE tenant_id = ${DEMO}
                   AND kind = 'low_add_to_cart' AND subject = '${weak}')`;
  const seeded = `tenant_id = ${DEMO} AND created_by = '${MARK}'`;
  sql(`INSERT INTO ai_theme_runs (tenant_id, base_revision_id, prompt, status, created_by, insight_id)
       SELECT ${DEMO}, revision_id, 'Show the add to cart button above the fold.', 'accepted',
              '${MARK}', ${signal}
       FROM theme_active WHERE tenant_id = ${DEMO}`);
  sql(`INSERT INTO theme_revisions (tenant_id, number, artifact_id, origin, source_key, change,
                                    status, created_by, ai_run_id, published_at)
       SELECT ${DEMO}, (SELECT max(number) + 1 FROM theme_revisions WHERE tenant_id = ${DEMO}),
              r.artifact_id, 'custom', 'e2e/insights.tar.gz', 'ai', 'superseded', '${MARK}', run.id,
              (current_date - 20) + time '12:00'
       FROM theme_active a JOIN theme_revisions r ON r.id = a.revision_id
       JOIN ai_theme_runs run ON run.tenant_id = a.tenant_id AND run.created_by = '${MARK}'
       WHERE a.tenant_id = ${DEMO}`);
  sql(`UPDATE ai_theme_runs SET revision_id = (SELECT id FROM theme_revisions WHERE ${seeded})
       WHERE ${seeded}`);
  const number = sql(`SELECT number FROM theme_revisions WHERE ${seeded}`);
  productViews(weak, 2_000, 20, BEFORE);
  productViews(weak, 2_500, 75, AFTER);

  const admin = await signInOwner(browser);
  await admin.setViewportSize({ width: 390, height: 844 });
  await admin.goto("/insights");
  const product = admin
    .getByRole("list", { name: "Insights" })
    .getByRole("region", { name: weakHeading(), exact: true });
  const change = product.getByRole("region", { name: "Before and after the theme change" });
  await expect(
    change.getByText(`Theme version ${number} published on ${day(20)}`, { exact: true }),
  ).toBeVisible();
  await expect(change.getByRole("term")).toHaveText([
    `Before (${day(34)} – ${day(21)})`,
    `After (${day(19)} – ${day(6)})`,
  ]);
  await expect(change.getByRole("definition")).toHaveText([
    "1% of 2,000 views",
    "3% of 2,500 views",
  ]);
  await expect(product.getByText(`Since ${day(1)}`, { exact: true })).toBeVisible();
  await change.scrollIntoViewIfNeeded();
  await expectAccessible(admin, "insight readout (phone)");
  await screenshot(admin, "insights-readout-phone");
  await admin.setViewportSize({ width: 1280, height: 900 });
  await change.scrollIntoViewIfNeeded();
  await expectAccessible(admin, "insight readout (desktop)");
  await screenshot(admin, "insights-readout-desktop");

  sql(
    `UPDATE theme_revisions SET published_at = (current_date - 3) + time '12:00' WHERE ${seeded}`,
  );
  await admin.reload();
  await expect(change.getByRole("term").last()).toHaveText(`After (${day(2)} – ${day(-11)})`);
  await expect(change.getByRole("definition").last()).toHaveText(`Collecting until ${day(-11)}`);

  sql(`UPDATE insight_signals SET status = 'resolved' WHERE id = ${signal}`);
  await admin.reload();
  await expect(product.getByText("No longer happens", { exact: true })).toBeVisible();
  await expect(product.getByText(`Last seen on ${day(0)}`, { exact: true })).toBeVisible();
  await expect(product.getByText(/^Since/)).toHaveCount(0);
  await expect(change).toBeVisible();

  await admin.context().close();
});

test("an accepted AI revision from an insight is tested instead of published", async ({
  browser,
}) => {
  const signal = `(SELECT id FROM insight_signals WHERE tenant_id = ${DEMO}
                   AND kind = 'slow_page' AND subject = 'blog:INP')`;
  const prompt = "Load the blog images lazily.";
  const run = sql(`WITH r AS (
      INSERT INTO ai_theme_runs (tenant_id, base_revision_id, prompt, status, created_by, insight_id)
      SELECT ${DEMO}, revision_id, '${prompt}', 'accepted', '${MARK}', ${signal}
      FROM theme_active WHERE tenant_id = ${DEMO} RETURNING id)
    SELECT id FROM r`);
  const revision = sql(`WITH v AS (
      INSERT INTO theme_revisions (tenant_id, number, artifact_id, origin, source_key, change,
                                   status, created_by, ai_run_id)
      SELECT ${DEMO}, (SELECT max(number) + 1 FROM theme_revisions WHERE tenant_id = ${DEMO}),
             r.artifact_id, 'custom', 'e2e/insights.tar.gz', 'ai', 'ready', '${MARK}', '${run}'
      FROM theme_active a JOIN theme_revisions r ON r.id = a.revision_id
      WHERE a.tenant_id = ${DEMO} RETURNING id)
    SELECT id FROM v`);
  sql(`UPDATE ai_theme_runs SET revision_id = '${revision}' WHERE id = '${run}'`);
  const number = sql(`SELECT number FROM theme_revisions WHERE id = '${revision}'`);
  const version = sql(`SELECT coalesce(legal_template_version, '') FROM pages WHERE ${COOKIES}`);
  if (version < COVERS_EXPERIMENTS) {
    cookieVersion = version;
    sql(`UPDATE pages SET legal_template_version = '${COVERS_EXPERIMENTS}' WHERE ${COOKIES}`);
  }
  const arms = JSON.stringify([
    { key: "control", weight: 50, config: {} },
    { key: "variant", weight: 50, config: { hero: {} } },
  ]);
  sql(`INSERT INTO experiments (tenant_id, name, version, arms, status, started_at)
       VALUES (${DEMO}, '${OTHER}', 1, '${arms}', 'running', now())`);

  const admin = await signInOwner(browser);
  await admin.setViewportSize({ width: 390, height: 844 });
  await admin.goto("/themes");
  const editor = admin.getByRole("region", { name: /Change with AI/ });
  await editor.locator("summary").filter({ hasText: "Show earlier requests" }).click();
  await editor.getByRole("button", { name: prompt }).click();
  const accepted = editor.getByRole("status").filter({ hasText: `Accepted as version ${number}.` });
  await expect(accepted.getByRole("button", { name: "Publish" })).toBeVisible();
  const testIt = accepted.getByRole("button", { name: "Test it on some visitors" });
  await expect(testIt).toBeVisible();
  await accepted.scrollIntoViewIfNeeded();
  await expectAccessible(admin, "test it (phone)");
  await screenshot(admin, "insights-test-it-phone");
  await admin.setViewportSize({ width: 1280, height: 900 });
  await accepted.scrollIntoViewIfNeeded();
  await expectAccessible(admin, "test it (desktop)");
  await screenshot(admin, "insights-test-it-desktop");

  await testIt.click();
  await expect(admin).toHaveURL(/\/experiments\/[0-9a-f-]{36}$/);
  const experiment = admin.url().split("/").pop() ?? "";
  expect(
    sql(`SELECT status, theme_revision_id FROM experiments WHERE id = '${experiment}'`),
    "a draft that tests the run's revision",
  ).toBe(`draft|${revision}`);
  const status = admin.getByRole("main").getByText(/^(Not started|Running)$/);
  await expect(status).toHaveText("Not started");
  const start = admin.getByRole("button", { name: "Start the test", exact: true });
  await start.click();
  await expect(
    admin.getByRole("alert").filter({ hasText: "Another test is running. End it first." }),
  ).toBeVisible();
  await expect(status).toHaveText("Not started");

  sql(`UPDATE experiments SET status = 'stopped', stop_reason = 'manual'
       WHERE tenant_id = ${DEMO} AND name = '${OTHER}'`);
  await start.click();
  await expect(status).toHaveText("Running");
  const readout = admin
    .getByRole("region", { name: "Result" })
    .locator("[aria-live=polite]")
    .first();
  await expect(readout).toHaveText("It is too early for a result");
  await admin.getByRole("main").getByRole("button", { name: "More actions" }).click();
  await expect(
    admin.getByRole("menuitem", { name: "End the test and keep version A" }),
  ).toBeVisible();

  await admin.goto("/insights");
  const card = admin.getByRole("list", { name: "Insights" }).getByRole("region", { name: SLOW });
  const latest = card.getByRole("region", { name: "Latest test" });
  await expect(latest.getByText("Running", { exact: true })).toBeVisible();
  await expect(latest.getByText("It is too early for a result.", { exact: true })).toBeVisible();
  await expect(latest.getByRole("link", { name: "Open the test" })).toHaveAttribute(
    "href",
    `/experiments/${experiment}`,
  );
  await latest.scrollIntoViewIfNeeded();
  await expectAccessible(admin, "insight experiment (desktop)");
  await screenshot(admin, "insights-experiment-desktop");
  await admin.setViewportSize({ width: 390, height: 844 });
  await latest.scrollIntoViewIfNeeded();
  await expectAccessible(admin, "insight experiment (phone)");
  await screenshot(admin, "insights-experiment-phone");

  await admin.context().close();
});
