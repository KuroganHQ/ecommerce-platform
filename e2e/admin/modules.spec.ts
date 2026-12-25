import { expect, type Page, test } from "@playwright/test";
import { expectAccessible } from "./support";

type Answer = { status: number; json?: unknown };
type Result = "passed" | "refused" | "unreachable";
type Field = {
  key: string;
  kind: "text" | "password";
  secret: boolean;
  required: boolean;
  min_length: number;
  max_length: number;
};
type Module = {
  key: string;
  group: "payment" | "delivery";
  services: string[];
  countries: string[];
  currencies: string[];
  fields: Field[];
  can_check: boolean;
  test_mode: boolean;
  set_up: boolean;
  check: { result: Result; at: string } | null;
  enabled: boolean;
  settings: Record<string, string>;
};

const EU =
  "AT BE BG HR CY CZ DK EE FI FR DE GR HU IE IT LV LT LU MT NL PL PT RO SK SI ES SE".split(" ");
const GOOD = "0123456789abcdef0123456789abcdef";
const WRONG = "ffffffffffffffffffffffffffffffff";
const problem = (status: number, code: string, more = {}): Answer => ({
  status,
  json: { type: "about:blank", title: code, status, code, detail: `server: ${code}`, ...more },
});

const secret = (key: string, kind: Field["kind"], min_length: number, max_length: number) => ({
  key,
  kind,
  secret: true,
  required: true,
  min_length,
  max_length,
});
const sender: Field = {
  key: "sender_label",
  kind: "text",
  secret: false,
  required: true,
  min_length: 1,
  max_length: 100,
};
const carrier = (key: string, more: Partial<Module>): Module => ({
  key,
  group: "delivery",
  services: [key],
  countries: ["CZ"],
  currencies: ["CZK"],
  fields: [sender],
  can_check: true,
  test_mode: false,
  set_up: false,
  check: null,
  enabled: false,
  settings: {},
  ...more,
});
const payment = (key: string, set_up: boolean, enabled: boolean): Module => ({
  ...carrier(key, { set_up, enabled }),
  group: "payment",
  countries: EU,
  currencies: ["CZK", "EUR", "PLN"],
  fields: [],
  can_check: false,
});
const newShop = () => ({
  packeta: carrier("packeta", {
    services: ["packeta_pickup", "packeta_home"],
    countries: ["CZ", "SK"],
    currencies: ["CZK", "EUR"],
    fields: [secret("api_password", "password", 32, 32), sender],
  }),
  ppl: carrier("ppl", {
    fields: [
      secret("client_id", "text", 3, 100),
      secret("client_secret", "password", 8, 500),
      sender,
    ],
  }),
  stripe: payment("stripe", true, true),
  bank_transfer: payment("bank_transfer", true, false),
  cod: payment("cod", false, false),
});
type Shop = ReturnType<typeof newShop>;

async function open(
  page: Page,
  {
    role = "owner",
    lang = "en",
    at = "/settings/modules",
    before = (_: Shop) => {},
  }: { role?: string; lang?: string; at?: string; before?: (shop: Shop) => void } = {},
) {
  const shops: Record<string, Shop> = { a: newShop(), b: newShop() };
  before(shops.a as Shop);
  const state = {
    shops,
    shop: shops.a as Shop,
    calls: [] as { shop: string; call: string; body?: unknown }[],
    stored: {} as Record<string, string>,
    answers: "" as "" | Result,
    hold: undefined as { call: string; until: Promise<void> } | undefined,
    refuse: undefined as { call: string; answer: Answer } | undefined,
  };
  const part = (value: unknown) => Buffer.from(JSON.stringify(value)).toString("base64url");
  const now = Math.floor(Date.now() / 1000);
  const claims = { sub: "u1", email: "me@example.test", iat: now, auth_time: now, exp: now + 3000 };
  await page.addInitScript((l) => localStorage.setItem("admin.locale", l), lang);
  await page.route("**/api/auth/**", (route) =>
    route.fulfill({
      json: route.request().url().endsWith("/token")
        ? { token: `${part({ alg: "none" })}.${part(claims)}.x` }
        : null,
    }),
  );
  const change = (shopId: string, module: Module, call: string, body: unknown): Answer => {
    if (call === "DELETE") {
      Object.assign(module, { set_up: false, check: null, enabled: false, settings: {} });
      return { status: 204 };
    }
    if (call === "PUT account") {
      const { settings } = body as { settings: Record<string, string> };
      const kept = `${shopId} ${module.key}`;
      for (const f of module.fields) {
        const value = settings[f.key] || (f.secret ? state.stored[`${kept} ${f.key}`] : "") || "";
        if (value.length < f.min_length || value.length > f.max_length)
          return problem(422, "invalid_carrier_account", { field: f.key });
        if (f.key === "api_password" && !/^[0-9a-f]+$/i.test(value))
          return problem(422, "invalid_carrier_account", { field: f.key });
        if (f.secret) state.stored[`${kept} ${f.key}`] = value;
        else module.settings[f.key] = value;
      }
      Object.assign(module, { set_up: true, check: null });
    }
    if (call === "POST check") {
      const wrong = Object.entries(state.stored).some(
        ([k, v]) => k.startsWith(`${shopId} ${module.key} `) && v === WRONG,
      );
      const result = state.answers || (wrong ? "refused" : "passed");
      module.check = { result, at: "2026-12-25T09:30:00Z" };
    }
    if (call === "PUT enabled") {
      const { enabled } = body as { enabled: boolean };
      if (enabled && module.check?.result !== "passed")
        return problem(409, "carrier_not_checked");
      module.enabled = enabled;
    }
    return { status: 200, json: module };
  };
  await page.route("**/admin/v1/**", async (route) => {
    const request = route.request();
    const path = new URL(request.url()).pathname.replace(/^.*\/admin\/v1/, "");
    const headers = {
      "access-control-allow-origin": new URL(page.url()).origin,
      "access-control-allow-headers":
        "authorization, content-type, x-tenant-id, idempotency-key, x-e2e-rate-key",
      "access-control-allow-methods": "*",
    };
    const send = ({ status, json }: Answer) =>
      json === undefined
        ? route.fulfill({ status, headers })
        : route.fulfill({ status, headers, json });
    const ok = (json: unknown) => send({ status: 200, json });
    if (request.method() === "OPTIONS") return route.fulfill({ status: 204, headers });
    if (path === "/me")
      return ok({
        user_id: "u1",
        email: "me@example.test",
        is_superadmin: false,
        memberships: ["a", "b"].map((s) => ({
          tenant_id: s,
          slug: s,
          name: `Shop ${s.toUpperCase()}`,
          role,
        })),
      });
    const shopId = request.headers()["x-tenant-id"] ?? "";
    const shop = shops[shopId];
    if (path === "/modules" && shop) {
      if (state.refuse?.call === "GET") return send(state.refuse.answer);
      return ok({ items: Object.values(shop) });
    }
    if (path === "/markets")
      return ok({
        items: [
          {
            id: "m1",
            name: "Czechia",
            currency: "CZK",
            country_codes: ["CZ"],
            default_locale: "cs",
            is_default: true,
          },
        ],
      });
    if (path === "/shipping-methods")
      return ok({
        items: ["packeta_pickup", "ppl", "personal_pickup"].map((kind) => ({
          id: kind,
          market_id: "m1",
          carrier: kind,
          name_i18n: { en: `By ${kind}` },
          description_i18n: {},
          price_minor: 7900,
          free_over_minor: null,
          cod_allowed: false,
          cod_fee_minor: 0,
          weight_tiers: [],
          position: 0,
          active: true,
        })),
      });
    const [, key, action] = /^\/(?:modules|carriers)\/([^/]+)(?:\/(.+))?$/.exec(path) ?? [];
    const module = shop && Object.values(shop).find((m) => m.key === key);
    if (!module) return ok({ items: [], next_cursor: null });
    const call = [request.method(), action].filter(Boolean).join(" ");
    const body = request.postDataJSON() ?? undefined;
    state.calls.push({ shop: shopId, call: `${call} ${key}`, ...(body && { body }) });
    if (state.hold?.call === call) await state.hold.until;
    if (state.refuse?.call === call) return send(state.refuse.answer);
    return send(change(shopId, module, call, body));
  });
  await page.goto(at);
  return state;
}

const row = (page: Page, name: string) =>
  page.getByRole("listitem").filter({ has: page.getByRole("heading", { name, exact: true }) });
const button = (page: Page, name: string, of: string) =>
  row(page, of).getByRole("button", { name: `${name}: ${of}`, exact: true });

test("a shop without a carrier gets Packeta running by keyboard alone", async ({ page }) => {
  const server = await open(page);
  const packeta = row(page, "Packeta");
  await expect(packeta).toContainText("Not set up");
  await button(page, "Set up", "Packeta").press("Enter");
  await expect(packeta.getByLabel("API password")).toBeFocused();
  await expect(packeta.getByLabel("API password")).toHaveAccessibleDescription(/User Support/);
  await page.keyboard.type(GOOD);
  await page.keyboard.press("Tab");
  await expect(packeta.getByLabel("Sender")).toBeFocused();
  await page.keyboard.type("My shop");
  await expect(packeta.getByLabel("API password")).toHaveValue(GOOD);
  await expect(packeta.getByLabel("Sender")).toHaveValue("My shop");
  await expectAccessible(page, "carrier form");
  await page.keyboard.press("Enter");

  await expect(packeta.getByRole("status")).toContainText("accepted the account");
  await expect(packeta.getByRole("status")).toContainText("2026");
  await expect(packeta.getByLabel("API password")).toHaveCount(0);
  await expect(button(page, "Switch on", "Packeta")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(packeta.getByText("On", { exact: true })).toBeVisible();
  await expect(button(page, "Switch off", "Packeta")).toBeFocused();
  expect(server.calls).toEqual([
    {
      shop: "a",
      call: "PUT account packeta",
      body: { settings: { api_password: GOOD, sender_label: "My shop" } },
    },
    { shop: "a", call: "POST check packeta" },
    { shop: "a", call: "PUT enabled packeta", body: { enabled: true } },
  ]);
  await expect(page.getByText(GOOD)).toHaveCount(0);
});
