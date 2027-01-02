import { expect, type Page, test } from "@playwright/test";
import { testContext } from "../rate-client";
import {
  createTenant,
  expectAccessible,
  magicLink,
  openPage,
  pngFixture,
  run,
  sql,
  tooWide,
  useEnglish,
} from "./support.ts";

test.describe.configure({ mode: "serial" });

const slug = `code-${run}`;
const owner = `code-owner-${run}@example.test`;
const TENANT = `(SELECT id FROM platform.tenants WHERE slug = '${slug}')`;
const CARD = "src/sections/hero.astro";
let page: Page;

const button = (name: string | RegExp) => page.getByRole("button", { name, exact: true });
const editor = (path: string) => page.getByRole("textbox", { name: path, exact: true });
const row = (path: string) => page.locator(`[role="treeitem"][data-path="${path}"]`);
const problems = () => page.getByRole("region", { name: "Problems" });
const changed = (text: string | RegExp) => expect(page.locator("main")).toContainText(text);
const versions = () =>
  sql(`SELECT string_agg(number || ' ' || change || ' ' || status, ', ' ORDER BY number)
       FROM theme_revisions WHERE tenant_id = ${TENANT}`).trim();
const madeFromTheFirst = (number: number) =>
  sql(`SELECT parent_id = (SELECT id FROM theme_revisions p WHERE p.tenant_id = r.tenant_id
                             AND p.number = 1) FROM theme_revisions r
       WHERE tenant_id = ${TENANT} AND number = ${number}`).trim();
const failBuild = (number: number) =>
  sql(`UPDATE theme_revisions SET status = 'failed', status_changed_at = now()
       WHERE tenant_id = ${TENANT} AND number = ${number}`);

async function hold(url: string): Promise<() => void> {
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route(url, async (route) => {
    if (route.request().method() === "POST") await held;
    await route.continue();
  });
  return release;
}

async function openFile(path: string) {
  await page.getByRole("searchbox", { name: "Search in files" }).fill(path);
  await page.getByRole("button", { name: path, exact: true }).click();
  await button("Clear the search").click();
  await expect(editor(path)).toBeVisible();
}

test.beforeAll(async ({ browser }) => {
  createTenant(slug, `Code ${run}`, owner);
  page = await (await testContext(browser)).newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await button("Email me a sign-in link").click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
});

test.afterAll(async () => {
  await page.context().close();
});

test("the tree opens files by keyboard and platform files are locked", async () => {
  await openPage(page, "Online store", "Theme code");
  await expect(page.getByRole("link", { name: "Developer documentation" })).toHaveAttribute(
    "href",
    `http://developers.localhost:${process.env.HTTP_PORT ?? "8080"}/themes/code-editor/`,
  );
  await expect(editor("src/pages/index.astro")).toBeVisible();
  await row("src/pages/index.astro").focus();
  await page.keyboard.press("ArrowLeft");
  await expect(row("src/pages/")).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect(row("src/pages/")).toHaveAttribute("aria-expanded", "false");
  await page.keyboard.press("End");
  await page.keyboard.press("Enter");
  await expect(editor("tsconfig.json")).toHaveAttribute("aria-readonly", "true");
  await changed("This file belongs to the platform, so you can only read it.");
  await editor("tsconfig.json").focus();
  await page.keyboard.type("x");
  await expect(button("Save as a version")).toBeDisabled();
  await expectAccessible(page, "theme code");
  await openFile("src/variants/home/shelves/hero.astro");
  await expect(row("src/variants/home/shelves/hero.astro")).toBeInViewport({ ratio: 1 });
  expect(await tooWide(page)).toEqual([]);
});

test("unsaved changes survive a reload and the check names the line", async () => {
  test.setTimeout(240_000);
  await openFile(CARD);
  await editor(CARD).focus();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("{missingName}");
  await changed(
    "1 file changed. Your changes stay in this browser until you save them as a version.",
  );
  await page.reload();
  await expect(editor(CARD)).toContainText("{missingName}");
  await changed("1 file changed.");

  await button("Check").click();
  await expect(problems()).toContainText("Problems: 1", { timeout: 200_000 });
  await editor(CARD).focus();
  await page.keyboard.press("ControlOrMeta+Home");
  await problems()
    .getByRole("button", { name: /hero\.astro, line \d+.*Cannot find name 'missingName'/ })
    .click();
  await expect(editor(CARD)).toBeFocused();
  await expect(page.locator(".cm-activeLine")).toContainText("{missingName}");
  await expectAccessible(page, "theme code with a problem");
  await page.keyboard.press("Shift+End");
  await page.keyboard.press("Shift+Home");
  await page.keyboard.type("<p>Handmade</p>");
  await changed("You have changed the files since this check.");
});

test("not even the last keys before a reload are lost", async () => {
  for (const mark of ["one", "two", "three", "four", "five", "six"]) {
    await editor(CARD).focus();
    await page.keyboard.press("ControlOrMeta+End");
    await page.keyboard.type(`<i>${mark}</i>`);
    await page.reload();
    await expect(editor(CARD)).toContainText(`<i>${mark}</i>`);
  }
});

test("a component, a picture and a changed file become a version of their own", async () => {
  test.setTimeout(240_000);
  await button("File actions").click();
  await page.getByRole("menuitem", { name: "Undo my changes" }).click();
  await expect(button("Save as a version")).toBeDisabled();
  await editor(CARD).focus();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.insertText("<p>Handmade</p>");
  await button("New").click();
  await page.getByRole("menuitem", { name: "New component" }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel("Name of the component").fill("Naše výhody");
  await expect(dialog).toContainText("src/sections/custom/nase-vyhody.astro");
  await button("Create").click();
  await expect(editor("src/sections/custom/nase-vyhody.astro")).toContainText("settings.heading");
  await page.getByLabel("Upload a picture or font").setInputFiles({
    name: "Můj Obrázek.PNG",
    mimeType: "image/png",
    buffer: pngFixture(4, 4),
  });
  await expect(page.getByRole("img", { name: "Picture public/muj-obrazek.png" })).toBeVisible();
  await page.keyboard.press("Escape");

  await button("Check").click();
  await expect(problems()).toContainText("No problem found.", { timeout: 200_000 });

  await button("Save as a version").click();
  await expectAccessible(page, "saving the code");
  await dialog.getByLabel("What you changed").fill("Handmade note");
  await dialog.getByRole("button", { name: "Save as a version" }).click();
  await changed("Version 2 is being checked");
  await changed("Handmade note");
  expect(versions()).toMatch(/^1 default published, 2 code (draft|building)$/);
  failBuild(2);
  await expect(button("Save as a version")).toBeDisabled();
  await openFile(CARD);
  await expect(editor(CARD)).toContainText("<p>Handmade</p>");
  await page.reload();
  await expect(page.getByLabel("Version", { exact: true })).toHaveValue(/.+/);
  await changed("Version 2 did not pass the checks");
});

test("a version published meanwhile is neither lost nor hidden", async () => {
  await page.goto("/themes/code");
  await openFile(CARD);
  await editor(CARD).focus();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("<p>Mine</p>");
  await changed("1 file changed.");
  sql(`WITH new AS (
         INSERT INTO theme_revisions (id, tenant_id, number, artifact_id, status, created_by)
         SELECT gen_random_uuid(), tenant_id, 3, artifact_id, 'published', 'test'
         FROM theme_revisions WHERE tenant_id = ${TENANT} AND number = 1 RETURNING id, tenant_id)
       UPDATE theme_active a SET revision_id = new.id FROM new WHERE a.tenant_id = new.tenant_id`);
  await button("Save as a version").click();
  await page.getByRole("dialog").getByRole("button", { name: "Save as a version" }).click();
  const dialog = page.getByRole("dialog", { name: "Your shop changed while you were working" });
  await expect(dialog).toContainText("Version 3 is in your shop now.");
  expect(versions()).not.toContain("4 code");
  await expectAccessible(page, "published meanwhile");
  await dialog.getByRole("button", { name: "Move my changes to version 3" }).click();
  await expect(dialog).toBeHidden();
  await expect(page.getByLabel("Version", { exact: true }).locator("option:checked")).toHaveText(
    "Version 3 · in your shop",
  );
  await expect(editor(CARD)).toContainText("<p>Mine</p>");
  await button("Save as a version").click();
  await page.getByRole("dialog").getByRole("button", { name: "Save as a version" }).click();
  await changed("Version 4 is being checked");
  failBuild(4);
  expect(madeFromTheFirst(4)).toBe("f");
});

test("what is added while a save runs is still there after it", async () => {
  await openFile(CARD);
  await editor(CARD).focus();
  await page.keyboard.press("ControlOrMeta+End");
  await page.keyboard.type("<p>Saved</p>");
  await button("Save as a version").click();
  const dialog = page.getByRole("dialog");
  const answer = await hold("**/themes/revisions/*/code");
  await dialog.getByRole("button", { name: "Save as a version" }).click();
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  await page.getByLabel("Upload a picture or font").setInputFiles({
    name: "late.png",
    mimeType: "image/png",
    buffer: pngFixture(4, 4),
  });
  await expect(page.locator("main")).toContainText("2 files changed.");
  answer();
  await expect(dialog).toBeHidden();
  failBuild(5);
  await changed("2 files changed.");
  await page.reload();
  await page.getByRole("button", { name: /^late\.png/ }).click();
  await expect(page.getByRole("img", { name: "Picture public/late.png" })).toBeVisible();
  await button("Save as a version").click();
  await dialog.getByRole("button", { name: "Save as a version" }).click();
  await changed("Version 6 is being checked");
  failBuild(6);
});

test("another version waits until the unsaved changes are decided", async () => {
  await openFile(CARD);
  await editor(CARD).focus();
  await page.keyboard.type("x");
  await changed("1 file changed.");
  await page
    .getByLabel("Version", { exact: true })
    .selectOption({ label: "Version 1 · Standard theme" });
  await changed("You have unsaved changes in version 6");
  await button("Go on with my changes").click();
  await changed("1 file changed.");
  await page
    .getByLabel("Version", { exact: true })
    .selectOption({ label: "Version 1 · Standard theme" });
  await button("Throw them away").click();
  await changed("This is version 1. Version 3 is in your shop now");
  await expect(button("Save as a version")).toBeDisabled();
});

test("a check belongs to the version and the changes it was made of", async () => {
  test.setTimeout(240_000);
  await button("Check").click();
  await expect(problems()).toContainText("No problem found.", { timeout: 200_000 });
  await expect(problems()).not.toContainText("You have changed the files");
  await page
    .getByLabel("Version", { exact: true })
    .selectOption({ label: "Version 3 · in your shop" });
  await expect(page).toHaveURL(/version=/);
  await expect(problems()).toBeHidden();
});

test("two tabs with different versions never mix their files", async () => {
  const pick = "Version 1 · Standard theme";
  const second = await page.context().newPage();
  await useEnglish(second);
  await second.goto("/themes/code");
  await expect(second.getByLabel("Version", { exact: true })).toBeVisible({ timeout: 30_000 });
  await page.goto("/themes/code");
  await page.getByLabel("Version", { exact: true }).selectOption({ label: pick });
  await expect(page).toHaveURL(/version=/);
  for (const [tab, file] of [
    [page, CARD],
    [second, "src/pages/index.astro"],
  ] as const) {
    await tab.getByRole("searchbox", { name: "Search in files" }).fill(file);
    await tab.getByRole("button", { name: file, exact: true }).click();
    await tab.getByRole("textbox", { name: file, exact: true }).focus();
    await tab.keyboard.press("ControlOrMeta+End");
    await tab.keyboard.type("<b>tab</b>");
    await expect(tab.locator("main")).toContainText("1 file changed.");
  }
  await second.close();
  await page.goto("/themes/code");
  await changed("1 file changed.");
  await expect(editor("src/pages/index.astro")).toBeVisible();
  await expect(page.getByLabel("Version", { exact: true }).locator("option:checked")).toHaveText(
    "Version 3 · in your shop",
  );
  await page.getByLabel("Version", { exact: true }).selectOption({ label: pick });
  await button("Throw them away").click();
  await expect(button("Save as a version")).toBeDisabled();
});

test("a refused check does not speak about another version", async () => {
  await page
    .getByLabel("Version", { exact: true })
    .selectOption({ label: "Version 1 · Standard theme" });
  await button("New").click();
  await page.getByRole("menuitem", { name: "New file" }).click();
  await page.getByLabel("Path of the file").fill("src/a name.ts");
  await button("Create").click();
  const answer = await hold("**/themes/revisions/*/code/check");
  await button("Check").click();
  await page
    .getByLabel("Version", { exact: true })
    .selectOption({ label: "Version 3 · in your shop" });
  await button("Throw them away").click();
  await expect(button("Save as a version")).toBeDisabled();
  answer();
  await changed("Some files cannot be saved.");
  await expect(problems()).toBeHidden();
});

test("a save that ends after the page was left takes its draft with it", async () => {
  await openPage(page, "Online store", "Theme");
  await openPage(page, "Online store", "Theme code");
  await openFile(CARD);
  await editor(CARD).focus();
  await page.keyboard.type("x");
  const answer = await hold("**/themes/revisions/*/code");
  await button("Save as a version").click();
  await page.getByRole("dialog").getByRole("button", { name: "Save as a version" }).click();
  await page.goBack();
  await expect(page.getByRole("heading", { name: "Theme", exact: true })).toBeVisible();
  answer();
  await expect.poll(versions).toContain("7 code");
  failBuild(7);
  await page.waitForLoadState("networkidle");
  await expect(page).toHaveURL(/\/themes$/);
  await openPage(page, "Online store", "Theme code");
  await expect(editor("src/pages/index.astro")).toBeVisible();
  await expect(button("Save as a version")).toBeDisabled();
});

test("on a phone the code can be read", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto("/themes/code");
  await changed("On a phone you can only read the code.");
  await expect(editor("src/pages/index.astro")).toHaveAttribute("aria-readonly", "true");
  await expect(button("Save as a version")).toHaveCount(0);
  await expectAccessible(page, "theme code on a phone");
  expect(await tooWide(page)).toEqual([]);
});

test("without the plan for it the code is read, not changed", async () => {
  sql(`UPDATE platform.tenants SET plan = 'trial', trial_ends_at = now() WHERE slug = '${slug}'`);
  sql(`INSERT INTO platform.subscriptions (tenant_id, stripe_customer_id, plan, status)
       VALUES (${TENANT}, 'cus_${slug}', 'launch', 'active')`);
  await page.goto("/themes/code");
  await expect(
    page.getByText("Your plan does not include changing the code of the theme."),
  ).toBeVisible();
  await expect(page.getByRole("main").getByRole("link", { name: "See the plans" })).toBeVisible();
  await openFile(CARD);
  await expect(editor(CARD)).toHaveAttribute("aria-readonly", "true");
  for (const name of ["New", "Check", "Save as a version", "File actions"])
    await expect(button(name)).toHaveCount(0);
  await expectAccessible(page, "theme code without the plan for it");
});
