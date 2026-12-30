import { gzipSync } from "node:zlib";
import { expect, type Page, test } from "@playwright/test";
import { expectAccessible, screenshot, signInOwner, sql, tooWide } from "./support.ts";

test.describe.configure({ mode: "serial" });

const DEMO = "(SELECT id FROM platform.tenants WHERE slug = 'demo')";
const NAME = "acme-studio/shop-theme";
const TOKENS = "theme.tokens.json";
let page: Page;
let port = "";
let before = 0;
let newest = 0;
let pushed = 0;

interface Hub {
  branches: Record<string, { sha: string; message: string; files: Record<string, string> }>;
  statuses: { sha: string; state: string; description: string; target_url: string }[];
  pulls: { title: string; base: string }[];
}
const mock = (path: string, init?: RequestInit) =>
  fetch(`http://mocks.localhost:${port}/github/test${path}`, init);
const hub = async () => (await (await mock(`/repos/${NAME}`)).json()) as Hub;
async function push(files: Record<string, string | null>, message: string) {
  const res = await mock(`/push/${NAME}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ files, message }),
  });
  const { sha, webhook } = (await res.json()) as { sha: string; webhook: number };
  expect(webhook, "the platform took the push").toBe(204);
  return sha;
}
const protect = (on: boolean) =>
  mock(`/protected/${NAME}`, {
    method: "PUT",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ protected: on }),
  });
const number = (what: string) =>
  Number(sql(`SELECT ${what} FROM theme_revisions r WHERE r.tenant_id = ${DEMO}`));
const live = () =>
  number(
    "max(number) FILTER (WHERE id = (SELECT revision_id FROM theme_active a WHERE a.tenant_id = r.tenant_id))",
  );
async function versionOf(sha: string): Promise<number> {
  const made = () =>
    sql(`SELECT r.number FROM theme_github_commits g JOIN theme_revisions r ON r.id = g.revision_id
         WHERE g.sha = '${sha}'`);
  await expect.poll(made, { timeout: 30_000 }).toMatch(/^\d+$/);
  return Number(made());
}
async function settled(version: number) {
  const state = () =>
    sql(`SELECT status || ' ' || coalesce(checks ->> 'failures', '') FROM theme_revisions
         WHERE tenant_id = ${DEMO} AND number = ${version}`);
  await expect
    .poll(state, { timeout: 8 * 60_000, intervals: [3000] })
    .not.toMatch(/^(draft|building|checking|$)/);
  expect(state()).toMatch(/^ready/);
}
async function publish(version: number, action = "Publish") {
  await page.goto("/themes");
  await page
    .locator("summary")
    .filter({ hasText: /^Show all versions/ })
    .click();
  await page.getByRole("button", { name: `Actions: Version ${version}`, exact: true }).click();
  await page.getByRole("menuitem", { name: action, exact: true }).click();
  await page.getByRole("dialog").getByRole("button", { name: action }).click();
  await expect(page.getByText(`Version ${version} is live.`)).toBeVisible();
}
function tarGz(files: Record<string, string>): Buffer {
  const blocks: Buffer[] = [];
  for (const [name, text] of Object.entries(files)) {
    const [body, h] = [Buffer.from(text, "base64"), Buffer.alloc(512)];
    h.write(name, 0, 100);
    h.write("0000644\0", 100);
    h.write(`${body.length.toString(8).padStart(11, "0")}\0`, 124);
    h.write("00000000000\0        0ustar\x0000", 136);
    const sum = h.reduce((a, b) => a + b, 0);
    h.write(`${sum.toString(8).padStart(6, "0")}\0 `, 148);
    blocks.push(h, body, Buffer.alloc((512 - (body.length % 512)) % 512));
  }
  return gzipSync(Buffer.concat([...blocks, Buffer.alloc(1024)]));
}
const plain = (file: string | undefined) => Buffer.from(file ?? "", "base64").toString();
const withBuy = (tokens: string | undefined, buy: string) => {
  const own = JSON.parse(plain(tokens));
  own.colors.buy = buy;
  return JSON.stringify(own, null, 2);
};
const main = () => page.getByRole("main");
const card = () => main().getByRole("region", { name: new RegExp(NAME) });

test.beforeAll(async ({ browser }) => {
  sql(`DELETE FROM theme_github_connections WHERE tenant_id = ${DEMO}`);
  page = await signInOwner(browser);
  port = new URL(page.url()).port;
  await mock("", { method: "DELETE" });
  before = live();
  newest = number("max(number)");
});

test.afterAll(async () => {
  sql(`DELETE FROM theme_github_connections WHERE tenant_id = ${DEMO}`);
  await page.context().close();
});

test("an owner connects an empty repository, and it gets the live theme", async () => {
  test.setTimeout(3 * 60_000);
  await page.goto("/themes");
  const entry = main().getByRole("region", { name: "Code on GitHub" });
  await entry.getByRole("link", { name: "Open" }).click();
  await expect(main().getByRole("heading", { name: "Connect a repository" })).toBeVisible();
  await expectAccessible(page, "github, not connected");
  await screenshot(page, "theme-github-start");
  await main().getByRole("button", { name: "Continue to GitHub" }).press("Enter");
  await page.getByRole("button", { name: "Install & Authorize" }).click();

  const repository = main().getByLabel("Repository", { exact: true });
  await expect(repository).toBeVisible();
  expect(new URL(page.url()).search, "no code stays in the address").toBe("");
  await expect(repository.locator("option")).toHaveText(["acme-studio/second-theme", NAME]);
  await expectAccessible(page, "github, choose");
  await screenshot(page, "theme-github-choose");
  await repository.selectOption(NAME);
  await main().getByRole("textbox", { name: "Branch" }).fill("nowhere");
  await main().getByRole("button", { name: "Connect", exact: true }).click();
  await expect(main().getByRole("alert")).toContainText("no branch with this name");
  await main().getByRole("textbox", { name: "Branch" }).fill("main");
  await protect(true);
  await main().getByRole("button", { name: "Connect", exact: true }).click();

  await expect(card().getByRole("alert")).toContainText("because its rules forbid it", {
    timeout: 90_000,
  });
  await expect(card().getByRole("alert")).toContainText("Changes must be made through a pull");
  await expectAccessible(page, "github, protected branch");
  await screenshot(page, "theme-github-protected");
  await protect(false);
  await card().getByRole("button", { name: "Read now" }).click();
  await expect(card().getByText("Connected", { exact: true })).toBeVisible({ timeout: 90_000 });
  await expect(card().getByRole("link", { name: `Version ${before}` })).toBeVisible();
  await expect(card()).toContainText("In your shop");
  await expectAccessible(page, "github, connected");
  await screenshot(page, "theme-github-connected");
  const files = Object.keys((await hub()).branches.main?.files ?? {});
  expect(files).toEqual(expect.arrayContaining([TOKENS, "src/pages/index.astro"]));
  expect(number("max(number)"), "the first commit makes no version").toBe(newest);
});

test("a push becomes a checked version and changes nothing for customers", async () => {
  test.setTimeout(9 * 60_000);
  const tokens = (await hub()).branches.main?.files[TOKENS];
  const files = { [TOKENS]: withBuy(tokens, "#86d7a8"), ".github/ci.yml": "on: push" };
  const sha = await push(files, "Green buy button");
  pushed = await versionOf(sha);
  await expect(card()).toContainText("Green buy button");
  await expect(card()).toContainText("Jana Vývojářka");
  await expect(card()).toContainText("1 file in the repository is not part of a theme");
  await settled(pushed);
  await expect(card()).toContainText("Ready to publish");
  await expect
    .poll(async () => (await hub()).statuses.filter((s) => s.sha === sha).map((s) => s.state))
    .toEqual(["pending", "success"]);
  expect(live()).toBe(before);
  const link = (await hub()).statuses.at(-1)?.target_url ?? "";
  await page.goto(link);
  await expect(page.getByRole("dialog", { name: `Checks of version ${pushed}` })).toBeVisible();
  await page.keyboard.press("Escape");
  const fresh = page.getByRole("region", { name: "New version" });
  await expect(fresh.getByRole("link", { name: /Green buy button/ })).toBeVisible();
  await screenshot(page, "theme-github-version");
});

test("a version published here goes to the branch", async () => {
  test.setTimeout(9 * 60_000);
  await publish(pushed);
  const { files = {} } = (await hub()).branches.main ?? {};
  const { ".github/ci.yml": _, ...theme } = files;
  const blue = withBuy(theme[TOKENS], "#9ad0f5");
  const own = { ...theme, [TOKENS]: Buffer.from(blue).toString("base64") };
  const uploaded = number("max(number)") + 1;
  await page.getByLabel("Theme file (.tar.gz)").setInputFiles({
    name: "blue.tar.gz",
    mimeType: "application/gzip",
    buffer: tarGz(own),
  });
  await expect(page.getByText(`Version ${uploaded} is being built and checked.`)).toBeVisible();
  await settled(uploaded);
  await publish(uploaded);
  await expect
    .poll(async () => (await hub()).branches.main?.message, { timeout: 30_000 })
    .toBe(`Shop theme: version ${uploaded}`);
  const head = (await hub()).branches.main;
  expect(JSON.parse(plain(head?.files[TOKENS])).colors.buy).toBe("#9ad0f5");
  expect(plain(head?.files[".github/ci.yml"]), "a file of theirs stays").toBe("on: push");
  await page.goto("/themes/github");
  await expect(card()).toContainText("Sent from your shop");
  await expect(card()).toContainText("Connected");
  expect(number("max(number)"), "our own commit makes no version").toBe(uploaded);

  await publish(pushed, "Go back to this version");
  await expect
    .poll(async () => (await hub()).branches.main?.message, { timeout: 30_000 })
    .toBe(`Shop theme: version ${pushed}`);
  const back = (await hub()).branches.main?.files;
  expect(JSON.parse(plain(back?.[TOKENS])).colors.buy).toBe("#86d7a8");
  expect((await hub()).pulls).toEqual([]);
  await page.goto("/themes/github");
  await expect(card()).toContainText(`Shop theme: version ${pushed}`);
});

test("a bad push says why, in the admin and on the commit", async () => {
  const sha = await push({ "src/.secret": "x" }, "Oops");
  const alert = card().getByRole("alert");
  await expect(alert).toContainText("could not make a version", { timeout: 30_000 });
  await expect(alert).toContainText("src/.secret");
  await expectAccessible(page, "github, bad push");
  const said = (await hub()).statuses.filter((s) => s.sha === sha);
  expect(said[0]?.state).toBe("failure");
  await page.setViewportSize({ width: 390, height: 844 });
  expect(await tooWide(page)).toEqual([]);
  await screenshot(page, "theme-github-390");
  await page.setViewportSize({ width: 1280, height: 800 });
});

test("disconnecting keeps the shop, and the shop goes back", async () => {
  await card().getByRole("button", { name: "Disconnect" }).press("Enter");
  const ask = page.getByRole("dialog", { name: "Disconnect the repository?" });
  await expectAccessible(page, "github, disconnect");
  await ask.getByRole("button", { name: "Disconnect" }).press("Enter");
  await expect(main().getByRole("heading", { name: "Connect a repository" })).toBeVisible();
  await publish(before, "Go back to this version");
  expect(live()).toBe(before);
});
