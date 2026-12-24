import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, tooWide } from "./support.ts";

const TENANT = "0193d1f0-0000-7000-8000-000000000001";
const RUN = "0193d1f0-0000-7000-8000-0000000000aa";
const STARTED = Date.now() - 60_000;
const at = (seconds: number) => new Date(STARTED + seconds * 1000).toISOString();

const version = (number: number, more: Record<string, unknown> = {}) => ({
  id: `0193d1f0-0000-7000-8000-0000000000${number}`,
  number,
  origin: "custom",
  change: "ai",
  status: "draft",
  artifact_id: null,
  created_by: "owner",
  created_at: at(number),
  status_changed_at: at(number),
  published_at: null,
  active: false,
  has_source: true,
  failures: [],
  ...more,
});
const live = version(1, {
  change: "default",
  status: "published",
  artifact_id: "live",
  active: true,
  created_at: at(-9000),
  published_at: at(-9000),
});
const built = (number: number, status = "checking") =>
  version(number, { status, artifact_id: `a${number}` });

type Edit = {
  status: string;
  latest?: ReturnType<typeof version>;
  versions: ReturnType<typeof version>[];
  steps: { tool: string; ok: boolean; at: string; detail: string }[];
  error?: string;
  summary?: string;
  report?: Record<string, unknown>;
  runs?: { id: string; [field: string]: unknown }[];
  sent?: unknown[];
  slow?: { versions?: Promise<void>; link?: Promise<void>; page?: Promise<void> };
};

async function open(page: Page, edit: Edit, locale = "en"): Promise<string[]> {
  const loads: string[] = [];
  const cors = {
    "access-control-allow-origin": "*",
    "access-control-allow-headers": "*",
    "access-control-allow-methods": "*",
  };
  const claims = {
    sub: "owner",
    email: "owner@lnen.example",
    exp: Math.floor(Date.now() / 1000) + 3600,
    iat: Math.floor(Date.now() / 1000),
  };
  const part = (v: object) => Buffer.from(JSON.stringify(v)).toString("base64url");
  const summary = () => ({
    id: RUN,
    prompt: "Bigger pictures",
    status: edit.status,
    cancel_requested: false,
    base_revision_id: live.id,
    revision_id: edit.latest?.id ?? null,
    revision_number: edit.latest?.number ?? null,
    turns: edit.steps.length,
    checks_run: edit.latest ? edit.latest.number - 11 : 0,
    tokens: 1,
    cost_micros: 1,
    error: edit.error ?? null,
    created_by: "owner",
    created_at: at(0),
    updated_at: new Date().toISOString(),
    insight_id: null,
    continues_run_id: null as string | null,
    chain_id: RUN,
    pictures: [] as string[],
  });
  const runs = () => (edit.runs ?? [{}]).map((r) => ({ ...summary(), ...r }));
  await page.addInitScript((l) => localStorage.setItem("admin.locale", l), locale);
  await page.route("**/api/auth/token", (route) =>
    route.fulfill({ json: { token: `${part({ alg: "EdDSA" })}.${part(claims)}.x` } }),
  );
  await page.route(/\/\/api\.[^/]+\//, async (route) => {
    const { pathname, port, protocol } = new URL(route.request().url());
    const preview = pathname.match(/\/themes\/revisions\/([^/]+)\/preview$/)?.[1];
    if (pathname.endsWith("/themes/revisions")) await edit.slow?.versions;
    if (preview) await edit.slow?.link;
    const number = [live, ...edit.versions].find((v) => v.id === preview)?.number;
    const run = runs().find((r) => pathname.endsWith(`/ai-runs/${r.id}`));
    if (route.request().method() === "POST" && pathname.endsWith("/ai-pictures"))
      if (route.request().postData() === "broken")
        return route.fulfill({
          headers: cors,
          status: 422,
          contentType: "application/problem+json",
          json: { type: "about:blank", title: "Refused", status: 422, code: "corrupt_image" },
        });
      else return route.fulfill({ headers: cors, status: 201, json: { id: crypto.randomUUID() } });
    if (route.request().method() === "POST" && pathname.endsWith("/ai-runs"))
      edit.sent?.push(route.request().postDataJSON());
    const json = pathname.endsWith("/v1/me")
      ? {
          user_id: "owner",
          email: claims.email,
          is_superadmin: false,
          memberships: [{ tenant_id: TENANT, name: "Demo", slug: "demo", role: "owner" }],
        }
      : preview
        ? {
            url: `${protocol}//preview-${number}--demo.localhost:${port}/?preview_token=t`,
            expires_at: at(9000),
          }
        : pathname.endsWith("/themes/revisions")
          ? { items: [...edit.versions, live] }
          : pathname.endsWith("/ai-runs")
            ? route.request().method() === "POST"
              ? runs()[0]
              : { items: runs(), provider: "fake" }
            : run
              ? {
                  run,
                  steps: edit.steps,
                  summary: edit.summary ?? null,
                  diff: null,
                  report: edit.report ?? null,
                  limits: { max_turns: 25, max_checks: 4 },
                }
              : { items: [] };
    return route.fulfill({ headers: cors, json });
  });
  await page.route(/\/\/preview-\d+--/, async (route) => {
    const url = new URL(route.request().url());
    const number = url.host.match(/^preview-(\d+)--/)?.[1];
    if (number !== "1") await edit.slow?.page;
    if (number !== "1") loads.push(`${number} ${url.pathname}`);
    return route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><html lang="en"><title>Shop</title><main><h1>Version ${number}</h1>
        <p>${url.pathname}</p><a href="/c/bags">Bags</a></main></html>`,
    });
  });
  await page.goto("/themes");
  return loads;
}

const panel = (page: Page) => page.getByRole("article");
const wrote = { tool: "write_file", ok: true, at: at(11), detail: "" };

test("the preview opens with the first build, follows the next one and leaves the focus alone", async ({
  page,
}) => {
  const edit: Edit = { status: "running", versions: [], steps: [] };
  const loads = await open(page, edit);
  const run = panel(page);
  const progress = run.getByRole("status");
  await expect(progress).toHaveText("AI is reading your theme.");
  await progress.evaluate((el) => {
    const said: string[] = [];
    Object.assign(window, { said });
    new MutationObserver(() => said.push(el.textContent ?? "")).observe(el, {
      childList: true,
      characterData: true,
      subtree: true,
    });
  });
  await expect(run.locator("iframe")).toHaveCount(0);

  edit.steps = [wrote];
  await expect(progress).toHaveText("AI is changing the theme.");
  edit.latest = version(12);
  edit.versions = [edit.latest];
  await expect(progress).toHaveText("We are building the new version.");
  await expect(run.locator("iframe")).toHaveCount(0);

  edit.versions = [built(12)];
  const first = run.getByRole("region", { name: "Preview of version 12" });
  await expect(first).toContainText("Checks still running");
  await expect(progress).toHaveText(/^We are checking the new version/);
  await expect(first.locator("iframe").contentFrame().getByRole("heading")).toHaveText(
    "Version 12",
  );
  await expect(run.getByRole("button", { name: /Accept|Publish/ })).toHaveCount(0);

  const stop = run.getByRole("button", { name: "Stop" });
  await stop.focus();
  await page.waitForTimeout(5000);
  expect(loads).toEqual(["12 /"]);

  edit.steps = [wrote, { tool: "run_checks", ok: false, at: at(12.5), detail: "" }];
  edit.latest = version(13);
  edit.versions = [edit.latest, built(12, "failed")];
  await expect(progress).toHaveText("We are building the new version.");
  await expect(first).toContainText("Checks still running");
  edit.versions = [built(13), built(12, "failed")];
  const second = run.getByRole("region", { name: "Preview of version 13" });
  await expect(second).toContainText("Checks still running");
  await expect(second.locator("iframe").contentFrame().getByRole("heading")).toHaveText(
    "Version 13",
  );
  await expect(stop).toBeFocused();
  expect(loads).toEqual(["12 /", "13 /"]);

  edit.versions = [built(13, "ready"), built(12, "failed")];
  edit.status = "succeeded";
  await expect(second).toContainText("Passed all checks");
  await expect(run.getByRole("button", { name: "Accept" })).toBeVisible();
  expect(loads).toEqual(["12 /", "13 /"]);
  const said = await page.evaluate(() => (window as unknown as { said: string[] }).said);
  expect(said.map((s) => s.trim())).toEqual([
    "AI is changing the theme.",
    "We are building the new version.",
    expect.stringMatching(/^We are checking the new version/),
    "We are building the new version.",
    expect.stringMatching(/^We are checking the new version/),
    "Ready for review",
  ]);
});

for (const late of ["versions", "link"] as const) {
  test(`the preview never mixes two builds while the ${late} answer is late`, async ({ page }) => {
    const failed = { tool: "run_checks", ok: false, at: at(200), detail: "" };
    const edit: Edit = {
      status: "running",
      latest: built(12, "failed"),
      versions: [built(12, "failed")],
      steps: [wrote, failed],
    };
    await open(page, edit);
    const run = panel(page);
    const accept = run.getByRole("button", { name: "Accept" });
    const shows = async (number: number, mark: string) => {
      const region = run.getByRole("region", { name: `Preview of version ${number}`, exact: true });
      await expect(region.getByText(mark, { exact: true })).toBeVisible();
      await expect(region.locator("iframe")).toHaveAttribute(
        "title",
        `Preview of version ${number}`,
      );
      await expect(region.locator("iframe").contentFrame().getByRole("heading")).toHaveText(
        `Version ${number}`,
      );
      await expect(region.getByRole("link", { name: "Open in a new tab" })).toHaveAttribute(
        "href",
        new RegExp(`//preview-${number}--`),
      );
    };
    await shows(12, "Checks still running");

    let answer = () => {};
    edit.slow = { [late]: new Promise<void>((resolve) => (answer = resolve)) };
    edit.latest = built(13, "ready");
    edit.versions = [edit.latest, built(12, "failed")];
    edit.status = "succeeded";
    await expect(run.getByRole("status")).toHaveText("Ready for review");
    await page.waitForTimeout(500);
    await shows(12, "Did not pass the checks");
    await expect(accept).toHaveCount(0);

    answer();
    await shows(13, "Passed all checks");
    await expect(accept).toBeVisible();
  });
}

for (const key of ["Enter", "Tab"]) {
  test(`${key} in the old build cannot hold back the new one, which takes over the focus`, async ({
    page,
  }) => {
    const edit: Edit = {
      status: "running",
      latest: built(12),
      versions: [built(12)],
      steps: [wrote],
    };
    const loads = await open(page, edit);
    const frame = panel(page).locator("iframe");
    await frame.contentFrame().getByRole("link", { name: "Bags" }).focus();
    await expect(frame).toBeFocused();
    let answer = () => {};
    edit.slow = { page: new Promise<void>((resolve) => (answer = resolve)) };
    edit.latest = built(13, "ready");
    edit.versions = [edit.latest, built(12, "failed")];
    await expect(frame).toHaveAttribute("title", "Preview of version 13");
    await expect(frame).toBeFocused();
    expect(page.frames().filter((f) => f.url().includes("//preview-12--"))).toEqual([]);
    if (key === "Enter") await page.keyboard.press(key);
    answer();
    await expect(frame.contentFrame().getByRole("heading")).toHaveText("Version 13");
    await expect(frame).toBeFocused();
    if (key === "Tab") {
      await page.keyboard.press(key);
      await expect(frame.contentFrame().getByRole("link", { name: "Bags" })).toBeFocused();
    }
    expect(loads).toEqual(["12 /", "13 /"]);
  });
}

test("phone and computer widths switch by keyboard without loading the page again", async ({
  page,
}) => {
  const edit: Edit = {
    status: "running",
    latest: built(12),
    versions: [built(12)],
    steps: [wrote],
  };
  const loads = await open(page, edit);
  const preview = panel(page).getByRole("region", { name: "Preview of version 12" });
  const shown = () =>
    preview.locator("html, iframe").evaluate((el) => (el as HTMLElement).offsetWidth);
  await expect(preview.getByRole("radio", { name: "Computer" })).toBeChecked();
  await expect.poll(shown).toBe(1280);
  const element = await preview.locator("iframe").elementHandle();
  await preview.getByRole("radio", { name: "Computer" }).focus();
  await page.keyboard.press("ArrowLeft");
  await expect(preview.getByRole("radio", { name: "Phone" })).toBeChecked();
  await expect.poll(shown).toBe(390);
  expect(await element?.evaluate((el) => el.isConnected)).toBe(true);
  expect(loads).toEqual(["12 /"]);
});

const nothingToDecide =
  /^(Accept|Discard|Publish|Test it on some visitors|Přijmout|Zahodit|Zveřejnit|Vyzkoušet na části návštěvníků|Prijať|Zahodiť|Zverejniť|Vyskúšať na časti návštevníkov)$/;

const words = {
  en: [
    "Nothing to change",
    "Why nothing changed",
    "1.72 s, the target is 1.5 s",
    "These pages load slower than our target.",
  ],
  cs: [
    "Není co měnit",
    "Proč se nic nezměnilo",
    "1,72 s, cíl je 1,5 s",
    "Tyto stránky se načítají pomaleji, než je náš cíl.",
  ],
  sk: [
    "Netreba nič meniť",
    "Prečo sa nič nezmenilo",
    "1,72 s, cieľ je 1,5 s",
    "Tieto stránky sa načítavajú pomalšie, než je náš cieľ.",
  ],
} as const;

for (const [locale, [unchanged, why, slow]] of Object.entries(words)) {
  test(`nothing to change is told with its reason and without an error (${locale})`, async ({
    page,
  }) => {
    const summary = "The free shipping bar is already on every page.";
    await open(page, { status: "unchanged", versions: [], steps: [], summary }, locale);
    const run = panel(page);
    await expect(run.getByRole("heading", { level: 3 })).toContainText(unchanged);
    await expect(run.getByRole("heading", { name: why })).toBeVisible();
    await expect(run.getByText(summary)).toBeVisible();
    await expect(run.getByRole("alert")).toHaveCount(0);
    await expect(run.getByRole("button", { name: nothingToDecide })).toHaveCount(0);
    await expect(run.locator("iframe")).toHaveCount(0);
    await expectAccessible(page, `AI edit with nothing to change, ${locale}`);
  });

  test(`a page over the speed target is named in a version that passed (${locale})`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const pages = [
      { path: "/", kind: "home", lcp_ms: 1400 },
      { path: "/p/x", kind: "product", lcp_ms: 1720, missed_lcp_target_ms: 1500 },
    ];
    const latest = built(12, "ready");
    const report = { failures: [], steps: [{ name: "budget", status: "passed", pages }] };
    await open(
      page,
      { status: "succeeded", latest, versions: [latest], steps: [], report },
      locale,
    );
    const run = panel(page);
    await expect(run.getByRole("listitem").filter({ hasText: slow })).toHaveCount(1);
    await expect(run.getByRole("alert")).toHaveCount(0);
    expect(await tooWide(page)).toEqual([]);
    await expectAccessible(page, `AI edit with a slow page, ${locale}`);
  });
}

for (const [locale, [, , slow, onlySlow]] of Object.entries(words)) {
  test(`a slow page that failed another check is only called slow (${locale})`, async ({
    page,
  }) => {
    const pages = [
      { path: "/p/x", kind: "product", lcp_ms: 1720, tbt_ms: 240, missed_lcp_target_ms: 1500 },
    ];
    const latest = built(12, "failed");
    const failure = "budget /p/x: TBT 240 ms > 150";
    const report = { failures: [failure], steps: [{ name: "budget", status: "failed", pages }] };
    await open(page, { status: "failed", latest, versions: [latest], steps: [], report }, locale);
    const run = panel(page);
    await expect(run.getByText(failure)).toBeVisible();
    await expect(run.getByRole("listitem").filter({ hasText: slow })).toHaveCount(1);
    await expect(run.getByText(onlySlow, { exact: true })).toBeVisible();
  });
}

test("the merchant stays on another page until the next build exists", async ({ page }) => {
  const edit: Edit = {
    status: "running",
    latest: built(12),
    versions: [built(12)],
    steps: [wrote],
  };
  const loads = await open(page, edit);
  const frame = panel(page).locator("iframe").contentFrame();
  await frame.getByRole("link", { name: "Bags" }).click();
  await expect(frame.getByText("/c/bags")).toBeVisible();
  edit.steps = [wrote, wrote];
  await expect(panel(page).getByText("Step 2 of at most 25")).toBeVisible();
  await expect(frame.getByText("/c/bags")).toBeVisible();
  edit.latest = built(13);
  edit.versions = [built(13), built(12, "failed")];
  await expect(frame.getByRole("heading")).toHaveText("Version 13");
  expect(loads).toEqual(["12 /", "12 /c/bags", "13 /"]);
});

for (const status of ["failed", "cancelled"]) {
  test(`an edit that is ${status} keeps its last build, marked as not passed`, async ({ page }) => {
    await open(page, {
      status,
      latest: version(13, { status: "failed" }),
      versions: [version(13, { status: "failed" }), built(12, "failed")],
      steps: [wrote],
      error: status === "failed" ? "repair_limit: the checks still failed" : undefined,
    });
    const run = panel(page);
    if (status === "cancelled") {
      await page.locator("summary").filter({ hasText: "Show earlier requests" }).click();
      await page.getByRole("button", { name: "Bigger pictures" }).click();
    }
    const preview = run.getByRole("region", { name: "Preview of version 12" });
    await expect(preview).toContainText("Did not pass the checks");
    await expect(preview.locator("iframe")).toBeVisible();
    await expect(run.getByRole("button", { name: /Accept|Publish/ })).toHaveCount(0);
  });
}

test("a stopped edit shows how its build ended and why it cannot be accepted", async ({ page }) => {
  const edit: Edit = {
    status: "running",
    latest: built(12),
    versions: [built(12)],
    steps: [wrote],
  };
  await open(page, edit);
  const run = panel(page);
  const preview = run.getByRole("region", { name: "Preview of version 12", exact: true });
  const why = run.getByText("This edit was stopped, so it cannot be accepted.");
  await expect(preview).toContainText("Checks still running");
  await expect(why).toHaveCount(0);
  await run.getByRole("button", { name: "Stop" }).click();
  edit.status = "cancelled";
  edit.latest = built(12, "ready");
  edit.versions = [edit.latest];
  await expect(why).toBeVisible();
  await expect(preview).toContainText("Passed all checks");
  await expect(run.getByRole("button", { name: "Accept" })).toHaveCount(0);
});

for (const [locale, title, mark, phone, checking] of [
  ["en", "Preview of version 12", "Checks still running", "Phone", "We are checking"],
  ["cs", "Náhled verze 12", "Kontroly ještě běží", "Telefon", "Kontrolujeme novou verzi"],
  ["sk", "Náhľad verzie 12", "Kontroly ešte bežia", "Telefón", "Kontrolujeme novú verziu"],
] as const) {
  test(`a phone shows the running edit in ${locale}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(
      page,
      { status: "running", latest: built(12), versions: [built(12)], steps: [wrote] },
      locale,
    );
    const run = panel(page);
    const preview = run.getByRole("region", { name: title });
    await expect(run.getByRole("status")).toContainText(checking);
    await expect(preview).toContainText(mark);
    await expect(preview.getByRole("radio", { name: phone })).toBeChecked();
    await expect(preview.locator("iframe")).toBeVisible();
    expect(await tooWide(page)).toEqual([]);
    expect(
      await page.evaluate(() => document.documentElement.scrollWidth - window.innerWidth),
    ).toBeLessThanOrEqual(0);
    await expectAccessible(page, `running AI edit, ${locale}`, { withoutFrame: title });
  });
}

const chain = {
  en: {
    steps: "Steps of this design",
    from: "Continues from step 1",
    next: "What should change next?",
    go: "Continue from here",
    file: "Pictures (up to 3)",
    remove: "Remove shop.png",
    wrongType: "Only JPEG, PNG, WebP and GIF images are supported.",
    borrowed: "This step has no version of its own. You see the one from step 2, where it started.",
  },
  cs: {
    steps: "Kroky tohoto návrhu",
    from: "Pokračuje od kroku 1",
    next: "Co se má změnit dál?",
    go: "Pokračovat odsud",
    file: "Obrázky (nejvýše 3)",
    remove: "Odebrat shop.png",
    wrongType: "Podporované jsou jen obrázky JPEG, PNG, WebP a GIF.",
    borrowed: "Tento krok nemá vlastní verzi. Vidíte verzi z kroku 2, od kterého začal.",
  },
  sk: {
    steps: "Kroky tohto návrhu",
    from: "Pokračuje od kroku 1",
    next: "Čo sa má zmeniť ďalej?",
    go: "Pokračovať odtiaľto",
    file: "Obrázky (najviac 3)",
    remove: "Odstrániť shop.png",
    wrongType: "Podporované sú len obrázky JPEG, PNG, WebP a GIF.",
    borrowed: "Tento krok nemá vlastnú verziu. Vidíte verziu z kroku 2, od ktorého začal.",
  },
} as const;

const picture = (name: string, mimeType = "image/png") => ({
  name,
  mimeType,
  buffer: Buffer.from("x"),
});

const id = (n: number) => `0193d1f0-0000-7000-8000-0000000000b${n}`;
const step = (n: number, from: number | undefined) => ({
  id: id(n),
  prompt: `Request ${n}`,
  chain_id: id(1),
  continues_run_id: from ? id(from) : null,
  revision_id: version(11 + n).id,
  revision_number: 11 + n,
  created_at: at(10.5 + n),
});

for (const [locale, say] of Object.entries(chain)) {
  test(`a discarded step and one without a version are shown and continued (${locale})`, async ({
    page,
  }) => {
    const edit: Edit = {
      status: "succeeded",
      versions: [built(13, "ready"), built(12, "ready")],
      steps: [],
      runs: [
        { ...step(3, 2), status: "unchanged", revision_id: null, revision_number: null },
        { ...step(2, 1), status: "discarded", insight_id: id(9) },
        step(1, undefined),
      ],
    };
    await open(page, edit, locale);
    const run = panel(page);
    const shows13 = async () => {
      await expect(run.locator("iframe").contentFrame().getByRole("heading")).toHaveText(
        "Version 13",
      );
      await expect(run.getByRole("textbox", { name: say.next })).toBeVisible();
      await expect(run.getByRole("button", { name: nothingToDecide })).toHaveCount(0);
    };
    await expect(run.getByRole("heading", { level: 3 })).toContainText("Request 3");
    await shows13();
    await expect(run.getByText(say.borrowed)).toBeVisible();
    await expectAccessible(page, `a step without a version, ${locale}`);

    await page
      .getByRole("region", { name: say.steps })
      .getByRole("button", { name: "2. Request 2" })
      .click();
    await expect(run.getByRole("heading", { level: 3 })).toContainText("Request 2");
    await shows13();
    await expect(run.getByText(say.borrowed)).toHaveCount(0);
  });

  test(`the keyboard keeps its place while pictures are added (${locale})`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const edit: Edit = { status: "failed", versions: [], steps: [], runs: [step(1, undefined)] };
    await open(page, edit, locale);
    const run = panel(page);
    const file = run.getByLabel(say.file);
    const choose = async (name: string, buffer = "x") => {
      const chooser = page.waitForEvent("filechooser");
      await page.keyboard.press("Enter");
      await (await chooser).setFiles({ ...picture(name), buffer: Buffer.from(buffer) });
    };
    await file.focus();
    await choose("broken.png", "broken");
    await expect(run.getByRole("alert")).toBeVisible();
    await expect(file, "after a refusal").toBeFocused();
    await choose("shop.png");
    await expect(run.getByText("shop.png")).toBeVisible();
    await expect(file, "after a success").toBeFocused();
    await choose("b.png");
    await expect(run.getByText("b.png")).toBeVisible();
    await choose("c.png");
    await expect(file).toHaveCount(0);
    const chosen = run.getByRole("list").filter({ hasText: "shop.png" });
    await expect(chosen, "the picker is gone").toBeFocused();
    await page.keyboard.press("Tab");
    await expect(run.getByRole("button", { name: say.remove })).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(file, "after a picture was removed").toBeFocused();
  });

  test(`an earlier step is shown again and continued with pictures (${locale})`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const sent: unknown[] = [];
    const edit: Edit = {
      status: "succeeded",
      versions: [built(14, "ready"), built(13, "ready"), built(12, "ready")],
      steps: [],
      runs: [step(3, 1), step(2, 1), step(1, undefined)],
      sent,
    };
    await open(page, edit, locale);
    const steps = page.getByRole("region", { name: say.steps });
    await expect(steps.getByRole("listitem")).toHaveCount(3);
    await expect(steps.getByRole("listitem").nth(2)).toContainText(say.from);
    await expect(steps.getByText(say.from)).toHaveCount(1);
    const run = panel(page);
    await expect(run.locator("iframe").contentFrame().getByRole("heading")).toHaveText(
      "Version 14",
    );
    const next = run.getByRole("textbox", { name: say.next });
    await next.fill("Make it blue");

    const chosen = steps.getByRole("button", { name: "1. Request 1" });
    await chosen.focus();
    await page.keyboard.press("Enter");
    await expect(steps.getByRole("button", { name: "1. Request 1" })).toHaveAttribute(
      "aria-current",
      "step",
    );
    await expect(run.locator("iframe").contentFrame().getByRole("heading")).toHaveText(
      "Version 12",
    );
    await expect(next, "a half-written request survives a look at another step").toHaveValue(
      "Make it blue",
    );
    await expect(chosen, "the chosen step keeps the focus").toBeFocused();
    await page.keyboard.press("Tab");
    await expect(steps.getByRole("button", { name: "2. Request 2" })).toBeFocused();

    const file = run.getByLabel(say.file);
    await file.setInputFiles(picture("a.pdf", "application/pdf"));
    await expect(run.getByRole("alert")).toHaveText(say.wrongType);
    for (const name of ["shop.png", "b.png", "c.png"]) await file.setInputFiles(picture(name));
    await expect(run.getByRole("alert")).toHaveCount(0);
    await expect(file, "no fourth picture").toHaveCount(0);
    await run.getByRole("button", { name: say.remove }).click();
    await expect(file).toBeVisible();
    expect(await tooWide(page)).toEqual([]);
    await expectAccessible(page, `steps of an AI design, ${locale}`);

    await run.getByRole("button", { name: say.go }).click();
    await expect.poll(() => sent).toHaveLength(1);
    expect(sent[0]).toMatchObject({
      prompt: "Make it blue",
      continues_run_id: id(1),
      pictures: [{ name: "b.png" }, { name: "c.png" }],
    });
    await expect(steps.getByRole("heading")).toBeFocused();
  });
}
