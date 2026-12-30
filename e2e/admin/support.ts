/** Helpers for the admin e2e suite: stack env, superadmin CLI, Mailpit, axe, screenshots. */

import { execFileSync } from "node:child_process";
import { createHash, createHmac } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32, deflateSync } from "node:zlib";
import AxeBuilder from "@axe-core/playwright";
import { type Browser, expect, type Locator, type Page } from "@playwright/test";
import { testContext } from "../rate-client";

export const root = join(dirname(fileURLToPath(import.meta.url)), "../..");

/** `.env` values (the Makefile and compose read the same file); the process env wins. */
export function env(name: string, fallback: string): string {
  if (process.env[name]) return process.env[name];
  try {
    const line = readFileSync(join(root, ".env"), "utf8")
      .split("\n")
      .find((l) => l.startsWith(`${name}=`));
    if (line) return line.slice(name.length + 1).trim();
  } catch {
    // No .env: defaults.
  }
  return fallback;
}

export const mailpit = `http://127.0.0.1:${env("MAILPIT_UI_PORT", "58025")}`;
export const run = Date.now().toString(36);

/** Direct exec avoids Compose's per-call project resolution and bounds a stuck test probe. */
export function dockerExec(service: "api" | "postgres" | "mocks", args: string[]): string {
  const project = env("COMPOSE_PROJECT_NAME", "ecommerce");
  return execFileSync("docker", ["exec", `${project}-${service}-1`, ...args], {
    cwd: root,
    env: process.env,
    encoding: "utf8",
    timeout: 20_000,
  });
}

export function dockerLogs(service: string): string {
  const project = env("COMPOSE_PROJECT_NAME", "ecommerce");
  return execFileSync("docker", ["logs", `${project}-${service}-1`], {
    encoding: "utf8",
    timeout: 20_000,
  });
}

/** Superadmin CLI in the api container (like `make admin args=...`). */
export function createTenant(
  slug: string,
  name: string,
  ownerEmail: string,
): { tenant_id: string } {
  const out = dockerExec("api", [
    "/usr/local/bin/api",
    "admin",
    "create-tenant",
    "--slug",
    slug,
    "--name",
    name,
    "--owner-email",
    ownerEmail,
  ]);
  return JSON.parse(out) as { tenant_id: string };
}

interface MailSummary {
  ID: string;
  Created: string;
}

/**
 * A sign-in link mailed to `to` after `since` (polls Mailpit for up to 15 s). Parallel test
 * files sign in the same owner at the same time; each claims a different link (a claim file
 * per link, created exclusively), so no two workers consume the same single-use link.
 */
export function magicLink(to: string, since: Date): Promise<string> {
  return mailedLink(to, since, /https?:\/\/[^\s"'<>]+magic-link\/verify[^\s"'<>]*/);
}

/** A password-reset link mailed to `to` after `since` (claimed like `magicLink`). */
export function resetLink(to: string, since: Date): Promise<string> {
  return mailedLink(to, since, /https?:\/\/[^\s"'<>]+\/reset-password\/[^\s"'<>]*/);
}

function claim(link: string): boolean {
  const file = join(tmpdir(), `e2e-link-${createHash("sha256").update(link).digest("hex")}`);
  try {
    writeFileSync(file, "", { flag: "wx" });
    return true;
  } catch {
    return false;
  }
}

async function mailedLink(to: string, since: Date, pattern: RegExp): Promise<string> {
  const deadline = Date.now() + 15_000;
  while (Date.now() < deadline) {
    const res = await fetch(`${mailpit}/api/v1/search?query=${encodeURIComponent(`to:"${to}"`)}`);
    const body = (await res.json()) as { messages: MailSummary[] };
    const fresh = body.messages
      .filter((m) => new Date(m.Created) >= since)
      .sort((a, b) => a.Created.localeCompare(b.Created));
    for (const m of fresh) {
      const msg = (await (await fetch(`${mailpit}/api/v1/message/${m.ID}`)).json()) as {
        Text: string;
        HTML: string;
      };
      const link = `${msg.Text}\n${msg.HTML}`.match(pattern)?.[0].replace(/&amp;/g, "&");
      if (link && claim(link)) return link;
    }
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error(`no link matching ${pattern} for ${to}`);
}

/** WCAG 2.0-2.2 A/AA automated checks: no violations of any impact. */
export async function expectAccessible(
  page: Page,
  name: string,
  { withoutFrame, within }: { withoutFrame?: string; within?: string } = {},
): Promise<void> {
  await expect(page.locator("body"), `${name}: every text got its values`).not.toContainText("{{");
  const scan = new AxeBuilder({ page });
  if (withoutFrame) scan.exclude(`iframe[title="${withoutFrame}"]`);
  if (within) scan.include(within);
  const result = await scan
    .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
    .analyze();
  const bad = result.violations.map(
    (v) => `${v.id} (${v.impact}): ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`,
  );
  expect(bad, `axe on ${name}`).toEqual([]);
}

/** Viewport screenshots for the PR, only when WP5_SCREENSHOTS is set. */
export async function screenshot(page: Page, name: string): Promise<void> {
  if (!process.env.WP5_SCREENSHOTS) return;
  const dir = join(root, "docs/screenshots/wp5");
  mkdirSync(dir, { recursive: true });
  await page.screenshot({ path: join(dir, `${name}.png`) });
}

/** A small valid RGB PNG (gradient) for the upload flow. */
export function pngFixture(width = 96, height = 64): Buffer {
  const chunk = (type: string, data: Buffer) => {
    const head = Buffer.alloc(8);
    head.writeUInt32BE(data.length, 0);
    head.write(type, 4, "ascii");
    const crc = Buffer.alloc(4);
    crc.writeUInt32BE(crc32(Buffer.concat([head.subarray(4), data])) >>> 0, 0);
    return Buffer.concat([head, data, crc]);
  };
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr.writeUInt8(8, 8); // bit depth
  ihdr.writeUInt8(2, 9); // RGB
  const rows: number[] = [];
  for (let y = 0; y < height; y++) {
    rows.push(0); // filter: none
    for (let x = 0; x < width; x++) rows.push((x * 255) / width, (y * 255) / height, 160);
  }
  return Buffer.concat([
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]),
    chunk("IHDR", ihdr),
    chunk("IDAT", deflateSync(Buffer.from(rows))),
    chunk("IEND", Buffer.alloc(0)),
  ]);
}

/** English UI for stable selectors. */
export async function useEnglish(page: Page): Promise<void> {
  await page.addInitScript(() => localStorage.setItem("admin.locale", "en"));
}

function base32(secret: string): Buffer {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  let bits = "";
  for (const c of secret.replace(/=+$/, "").toUpperCase()) {
    const v = alphabet.indexOf(c);
    if (v < 0) throw new Error("not base32");
    bits += v.toString(2).padStart(5, "0");
  }
  const bytes = bits.match(/.{8}/g) ?? [];
  return Buffer.from(bytes.map((b) => Number.parseInt(b, 2)));
}

let lastStep = -1;

/**
 * RFC 6238 TOTP (SHA-1, 30 s, 6 digits), as an authenticator app computes it. Each call uses a
 * fresh time step (waits for the next one if needed) so a code is never reused.
 */
export async function totp(secret: string): Promise<string> {
  let step = Math.floor(Date.now() / 30_000);
  if (step <= lastStep) {
    await new Promise((r) => setTimeout(r, (lastStep + 1) * 30_000 - Date.now() + 200));
    step = lastStep + 1;
  }
  lastStep = step;
  const counter = Buffer.alloc(8);
  counter.writeBigUInt64BE(BigInt(step));
  const hmac = createHmac("sha1", base32(secret)).update(counter).digest();
  const offset = (hmac[hmac.length - 1] ?? 0) & 0xf;
  const value = hmac.readUInt32BE(offset) & 0x7fffffff;
  return String(value % 1_000_000).padStart(6, "0");
}

/**
 * A read (or a job enqueue) as the database superuser in the postgres container, for
 * assertions the UI does not show (WP12: invoice dates, stock). Returns psql's unaligned output.
 */
export function sql(query: string): string {
  return dockerExec("postgres", ["psql", "-U", "postgres", "-d", "app", "-At", "-c", query]).trim();
}

export function enqueueJob(
  kind: string,
  tenantSql = "NULL",
  payload: Record<string, string> = {},
): string {
  if (!/^[a-z_.]+$/.test(kind)) throw new Error("bad job kind");
  const json = JSON.stringify(payload).replaceAll("'", "''");
  return sql(
    `SELECT queue.enqueue('${kind}', '${json}'::jsonb, ${tenantSql}, 'default', NULL, 3, 'e2e:${kind}:${Date.now()}')`,
  );
}

/** The seeded demo owner, signed in once per file (the auth service rate-limits sign-ins). */
export async function signInOwner(browser: Browser): Promise<Page> {
  const owner = "owner@lnen.example";
  const page = await (await testContext(browser)).newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(owner, since));
  return page;
}

export async function moreAction(page: Page, name: string): Promise<void> {
  await page.getByRole("button", { name: "More actions", exact: true }).click();
  await page.getByRole("menuitem", { name, exact: true }).click();
}

export async function rowAction(page: Page, row: string, name: string): Promise<void> {
  await page.getByRole("button", { name: `More actions: ${row}`, exact: true }).click();
  await page.getByRole("menuitem", { name, exact: true }).click();
}

export const tooWide = (page: Page): Promise<string[]> =>
  page.getByRole("main").evaluate((root) =>
    Array.from(root.querySelectorAll("table, ul, dl, form"))
      .filter((el) => el.getClientRects().length > 0)
      .filter((el) => {
        const box = el.getBoundingClientRect();
        const frame = (el.closest("section") ?? root).getBoundingClientRect();
        return box.right > frame.right + 1 || el.scrollWidth > el.clientWidth + 1;
      })
      .map((el) => `${el.tagName} ${el.scrollWidth} px`),
  );

export const mainMenu = (page: Page) => page.getByRole("navigation", { name: "Main navigation" });

export async function openPage(page: Page, ...path: string[]): Promise<void> {
  const menu = mainMenu(page);
  const back = menu.getByRole("link", { name: "Back to shop", exact: true });
  await expect(menu).toBeVisible();
  const inSettings = (await back.count()) > 0;
  const toSettings = path[0] === "Settings";
  if (inSettings && !toSettings) await back.click();
  for (const name of inSettings && toSettings ? path.slice(1) : path)
    await menu.getByRole("link", { name, exact: true }).click();
}

export const adminMoney = (money: { amount_minor: number; currency: string }) =>
  new Intl.NumberFormat("en", { style: "currency", currency: money.currency }).format(
    money.amount_minor / 100,
  );

export const assistant = (page: Page) =>
  page
    .getByRole("region", { name: "Assistant", exact: true })
    .or(page.getByRole("dialog", { name: "Assistant", exact: true }));

export async function newChat(page: Page): Promise<Locator> {
  const panel = assistant(page);
  const toggle = page.getByRole("button", { name: "Assistant", exact: true });
  await expect(toggle.or(panel).first()).toBeVisible();
  if (!(await panel.isVisible())) await toggle.click();
  await panel.getByRole("button", { name: "New chat" }).click();
  await expect(panel.getByText("What do you need?")).toBeVisible();
  return panel;
}

/** A new content page without sections; its editor is open afterwards. */
export async function emptyPage(page: Page, title: string): Promise<void> {
  await openPage(page, "Online store", "Pages");
  await page.getByRole("link", { name: "New page", exact: true }).first().click();
  await page.getByRole("radio", { name: /^Empty page/ }).check();
  await page.getByLabel("Title", { exact: true }).fill(title);
  await page.getByRole("button", { name: "Create page", exact: true }).click();
  await expect(page).toHaveURL(/\/content\/pages\/[0-9a-f-]{36}$/);
}

/** Polls `probe` until it returns a truthy value (or fails after `ms`). */
export async function eventually<T>(
  probe: () => T | Promise<T>,
  ms = 30_000,
): Promise<NonNullable<T>> {
  const deadline = Date.now() + ms;
  for (;;) {
    const v = await probe();
    if (v) return v as NonNullable<T>;
    if (Date.now() > deadline) throw new Error("condition not met in time");
    await new Promise((r) => setTimeout(r, 500));
  }
}

/** A Mailpit message with its attachments (newest to `to` whose subject contains `subject`). */
export async function mailWithAttachments(
  to: string,
  subject: string,
): Promise<{ Text: string; Attachments: { FileName: string; ContentType: string }[] }> {
  return eventually(async () => {
    const res = await fetch(`${mailpit}/api/v1/search?query=${encodeURIComponent(`to:"${to}"`)}`);
    const body = (await res.json()) as { messages: { ID: string; Subject: string }[] };
    const hit = body.messages.find((m) => m.Subject.includes(subject));
    if (!hit) return null;
    return (await (await fetch(`${mailpit}/api/v1/message/${hit.ID}`)).json()) as {
      Text: string;
      Attachments: { FileName: string; ContentType: string }[];
    };
  });
}

const tokens = new WeakMap<Page, { value: string; at: number }>();

/** One admin token per page for a minute: the sign-in service limits how often it gives one. */
async function adminToken(page: Page): Promise<string> {
  const known = tokens.get(page);
  if (known && Date.now() - known.at < 60_000) return known.value;
  const value = await page.evaluate(
    async () => (await (await fetch("/api/auth/token")).json()).token as string,
  );
  tokens.set(page, { value, at: Date.now() });
  return value;
}

export async function adminApi<T = { id: string }>(
  page: Page,
  method: string,
  path: string,
  body?: unknown,
): Promise<T> {
  const url = `http://api.localhost:${env("HTTP_PORT", "8080")}/admin/v1${path}`;
  const answer = await page.evaluate(
    async ([url, verb, payload, token]) => {
      const res = await fetch(url, {
        method: verb,
        headers: {
          authorization: `Bearer ${token}`,
          "content-type": "application/json",
          "x-tenant-id": localStorage.getItem("admin.tenant") ?? "",
        },
        body: payload,
      });
      return { ok: res.ok, status: res.status, text: await res.text() };
    },
    [
      url,
      method,
      body === undefined ? undefined : JSON.stringify(body),
      await adminToken(page),
    ] as const,
  );
  expect(answer.ok, `${method} ${path}: ${answer.status} ${answer.text}`).toBe(true);
  return JSON.parse(answer.text || "null");
}

export async function newShop(browser: Browser, slug: string): Promise<Page> {
  const owner = `${slug}@example.test`;
  createTenant(slug, slug, owner);
  const page = await (await testContext(browser)).newPage();
  await useEnglish(page);
  await page.goto("/login");
  const since = new Date(Date.now() - 1000);
  await page.getByLabel("Email").fill(owner);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(owner, since));
  await expect(page.getByRole("heading", { name: "Home", exact: true })).toBeVisible();
  return page;
}

/** Holds the answers of `method url`; the function it returns lets the next one through. */
export async function hold(page: Page, url: string, method: string) {
  const waiting: ((refuse: boolean) => void)[] = [];
  await page.route(url, async (route) => {
    if (route.request().method() !== method) return route.fallback();
    const refuse = await new Promise<boolean>((resolve) => waiting.push(resolve));
    if (!refuse) return route.continue();
    await route.fulfill({
      status: 409,
      contentType: "application/problem+json",
      headers: { "access-control-allow-origin": "*" },
      json: { type: "about:blank", title: "Conflict", status: 409, code: "test_refusal" },
    });
  });
  return {
    asked: () => expect.poll(() => waiting.length).toBeGreaterThan(0),
    answer: ({ refuse = false } = {}) => waiting.shift()?.(refuse),
  };
}

/** Clicks where `field` is and types, the way a person would, whatever the page allows. */
export async function typeAt(page: Page, field: Locator, text: string): Promise<void> {
  await field.scrollIntoViewIfNeeded();
  const box = await field.boundingBox();
  if (!box) throw new Error("the field is not on the page");
  await page.mouse.click(box.x + box.width / 2, box.y + box.height / 2);
  await page.keyboard.type(text);
}

export async function switchShop(of: Page, one: string, another: string): Promise<void> {
  const shops = mainMenu(of)
    .locator("xpath=..")
    .getByRole("button", { name: /^Shop: / });
  const other = ((await shops.getAttribute("aria-label")) ?? "").includes(one)
    ? `${another} ${run}`
    : `${one} ${run}`;
  await shops.click();
  await of.getByRole("menuitem", { name: other }).click();
  await expect(shops).toHaveAccessibleName(`Shop: ${other}`);
}

export async function signInByMail(browser: Browser, email: string): Promise<Page> {
  const own = await (await testContext(browser)).newPage();
  await useEnglish(own);
  await own.goto("/login");
  const since = new Date(Date.now() - 1000);
  await own.getByLabel("Email").fill(email);
  await own.getByRole("button", { name: "Email me a sign-in link" }).click();
  await own.goto(await magicLink(email, since));
  await expect(mainMenu(own)).toBeVisible();
  return own;
}
