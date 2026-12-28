import { expect, type Page, test } from "@playwright/test";
import { expectAccessible } from "./support";

type Answer = { status: number; json?: unknown };
type Result = "passed" | "refused" | "unreachable";
type Field = {
  key: string;
  group?: string;
  kind: "text" | "password" | "country" | "parcel_size" | "cod_service" | "payment_methods";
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
  check: { result: Result; at: string; part?: string | null; banks?: string[] } | null;
  enabled: boolean;
  account_version?: string;
  settings: Record<string, string>;
  open_to_customers?: boolean;
  return_url?: string;
};

const EU = "AT BE BG HR CY CZ DK EE FI FR DE GR HU IE IT LV LT LU MT NL PL PT RO SK SI ES SE".split(
  " ",
);
const GOOD = "0123456789abcdef0123456789abcdef";
const WRONG = "ffffffffffffffffffffffffffffffff";
const OTHER = "fedcba9876543210fedcba9876543210";
const CARDS_ONLY = "l7cardsonly";
const BANKS = ["Slovenská sporiteľňa", "Tatra banka"];
const FULL_APP = "full-app";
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
const payuFields = ["EUR", "CZK", "PLN"].flatMap((group) => {
  const field = (part: string, more: Partial<Field>): Field => ({
    key: `${group.toLowerCase()}_${part}`,
    group,
    kind: "password",
    secret: true,
    required: false,
    min_length: 32,
    max_length: 32,
    ...more,
  });
  return [
    field("pos_id", { kind: "text", secret: false, min_length: 1, max_length: 20 }),
    field("client_secret", {}),
    field("second_key", {}),
  ];
});
const GOPAY_ANSWERS: Record<string, { result: Result; part: string }> = {
  "8000000000": { result: "refused", part: "GOID" },
  "8000000403": { result: "refused", part: "API_RIGHTS" },
  "8000000404": { result: "passed", part: "GOID_NOT_PROVED" },
};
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
  gls: carrier("gls", {
    services: ["gls_address"],
    countries: ["CZ", "SK", "HU"],
    currencies: ["CZK", "EUR", "HUF"],
    fields: [
      { ...sender, key: "country", kind: "country", min_length: 2, max_length: 2 },
      { ...sender, key: "client_number" },
      { ...sender, key: "username" },
      secret("password", "password", 1, 100),
      sender,
    ],
  }),
  inpost: carrier("inpost", {
    services: ["inpost_address", "inpost_point"],
    countries: ["PL"],
    currencies: ["PLN"],
    fields: [
      { ...sender, key: "organization_id" },
      secret("token", "password", 1, 1800),
      { ...sender, key: "parcel_size", kind: "parcel_size", max_length: 1 },
    ],
  }),
  dpd_cz: carrier("dpd_cz", {
    services: ["dpd_cz_address"],
    countries: ["CZ", "SK"],
    currencies: ["CZK", "EUR"],
    fields: [
      secret("api_key", "password", 1, 500),
      { ...sender, key: "customer_number", min_length: 11, max_length: 12 },
      { ...sender, key: "address_id", max_length: 18 },
    ],
  }),
  balikovna: carrier("balikovna", {
    services: ["balikovna_point"],
    fields: [
      secret("api_token", "password", 1, 500),
      secret("secret_key", "password", 1, 500),
      { ...sender, key: "contract_id", max_length: 12 },
      { ...sender, key: "customer_id", max_length: 6 },
      { ...sender, key: "post_code", min_length: 5, max_length: 6 },
      { ...sender, key: "location_number", max_length: 9 },
      { ...sender, key: "cod_service", kind: "cod_service", min_length: 2, max_length: 4 },
      { ...sender, key: "cod_account", required: false, min_length: 7, max_length: 25 },
    ],
  }),
  stripe: payment("stripe", true, true),
  bank_transfer: payment("bank_transfer", true, false),
  cod: payment("cod", false, false),
  payu: carrier("payu", {
    group: "payment",
    services: [],
    countries: ["SK", "CZ", "PL"],
    currencies: ["EUR", "CZK", "PLN"],
    fields: payuFields,
  }),
  tatrapay: carrier("tatrapay", {
    group: "payment",
    services: [],
    countries: ["SK"],
    currencies: ["EUR"],
    fields: [
      { ...secret("client_id", "text", 1, 200), secret: false },
      secret("client_secret", "password", 1, 200),
    ],
  }),
  paypal: carrier("paypal", {
    group: "payment",
    services: [],
    countries: ["CZ", "PL", "SK"],
    currencies: ["CZK", "DKK", "EUR", "PLN", "SEK"],
    fields: [
      { ...secret("client_id", "text", 1, 200), secret: false },
      secret("client_secret", "password", 1, 200),
    ],
  }),
  besteron: carrier("besteron", {
    group: "payment",
    services: [],
    countries: ["SK", "CZ"],
    currencies: ["EUR", "CZK"],
    fields: [
      { ...secret("client_id", "text", 1, 20), secret: false },
      secret("payment_key", "password", 1, 200),
      secret("api_key", "password", 1, 200),
      { ...secret("methods", "text", 1, 200), kind: "payment_methods", secret: false },
    ],
  }),
  gopay: carrier("gopay", {
    group: "payment",
    services: [],
    countries: ["CZ", "SK"],
    currencies: ["CZK", "EUR"],
    fields: [
      { ...secret("goid", "text", 1, 200), secret: false },
      { ...secret("client_id", "text", 1, 200), secret: false },
      secret("client_secret", "password", 1, 200),
    ],
  }),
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
    holds: {} as Record<string, Promise<void> | undefined>,
    refuse: undefined as { call: string; answer: Answer } | undefined,
    lose: "",
    stripe: null as Answer["json"],
    stripeFails: false,
    addressLeft: false,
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
    if (call === "DELETE account") {
      const account = { account_version: undefined, check: null, settings: {} };
      Object.assign(module, { set_up: false, enabled: false, ...account });
      return state.addressLeft ? { status: 200, json: { address_left: true } } : { status: 204 };
    }
    if (call === "PUT account") {
      const { settings, account_version } = body as Pick<Module, "settings" | "account_version">;
      if (account_version && account_version !== module.account_version)
        return problem(409, "carrier_account_changed");
      const kept = `${shopId} ${module.key}`;
      for (const f of module.fields) {
        const pos = f.group && `${f.group.toLowerCase()}_pos_id`;
        if (pos && settings[pos] === undefined) continue;
        if (pos && !settings[pos]) settings[f.key] = state.stored[`${kept} ${f.key}`] = "";
        const value = settings[f.key] || (f.secret ? state.stored[`${kept} ${f.key}`] : "") || "";
        if (!value && !f.required) {
          delete module.settings[f.key];
          delete state.stored[`${kept} ${f.key}`];
          continue;
        }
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
      const wrong = Object.entries(state.stored).find(
        ([k, v]) => k.startsWith(`${shopId} ${module.key} `) && v === WRONG,
      );
      const cardsOnly = module.settings.client_id === CARDS_ONLY;
      const full = module.settings.client_id === FULL_APP;
      const answer = GOPAY_ANSWERS[module.settings.goid ?? ""];
      const field = module.fields.find((f) => wrong?.[0].endsWith(` ${f.key}`));
      const key = module.key === "besteron" ? field?.key.toUpperCase() : field?.group;
      const part = cardsOnly ? "BANK_TRANSFER" : full ? "ADDRESSES" : key;
      const result = state.answers || (wrong || cardsOnly || full ? "refused" : "passed");
      const banks = module.key === "tatrapay" && result === "passed" ? BANKS : [];
      module.check = { result, at: "2026-12-25T09:30:00Z", part, banks, ...answer };
    }
    if (call === "PUT enabled") {
      const { enabled } = body as { enabled: boolean };
      if (enabled && module.check?.result !== "passed") return problem(409, "carrier_not_checked");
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
      await state.holds.GET;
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
    const [, kind] = /^\/markets\/m1\/payment-methods(?:\/(.+))?$/.exec(path) ?? [];
    const methods = Object.values(shop ?? {}).filter((m) => m.group === "payment" && !m.can_check);
    const paid = methods.find((m) => m.key === kind);
    if (paid) paid.enabled = request.postDataJSON().enabled;
    if (path.startsWith("/markets/m1/payment-methods"))
      return ok({
        items: methods.map((m, position) => ({
          kind: m.key,
          market_id: "m1",
          enabled: m.enabled,
          available: m.set_up,
          unavailable_reason: null,
          name_i18n: {},
          instructions_i18n: {},
          fee_minor: 0,
          position,
        })),
      });
    if (path === "/markets/m1/bank-account") return send(problem(404, "not_found"));
    if (path === "/shipping-methods")
      return ok({
        items: ["packeta_pickup", "ppl", "inpost_address", "personal_pickup"].map((kind) => ({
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
    if (path === "/payments/stripe")
      return state.stripeFails
        ? send(problem(503, "unavailable"))
        : ok({ mode: "live", account: state.stripe });
    const [, key, action] = /^\/(?:modules|carriers)\/([^/]+)(?:\/(.+))?$/.exec(path) ?? [];
    const module = shop && Object.values(shop).find((m) => m.key === key);
    if (!module) return ok({ items: [], next_cursor: null });
    const call = [request.method(), action].filter(Boolean).join(" ");
    const body = request.postDataJSON() ?? undefined;
    state.calls.push({ shop: shopId, call: `${call} ${key}`, ...(body && { body }) });
    await state.holds[`${call} ${key}`];
    if (state.refuse?.call === call) return send(state.refuse.answer);
    const answer = change(shopId, module, call, body);
    return state.lose === call ? route.abort() : send(answer);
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

  await expect(packeta.getByRole("status")).toContainText("accepts this account");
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

test("GLS is set up by keyboard, its country is chosen from a list", async ({ page }) => {
  const server = await open(page);
  const gls = row(page, "GLS");
  const country = gls.getByLabel("Country of the account");
  await button(page, "Set up", "GLS").press("Enter");
  await expect(country).toBeFocused();
  await expect(country.getByRole("option")).toHaveText([
    "Choose a country",
    "Czechia",
    "Slovakia",
    "Hungary",
  ]);
  await saveAndCheck(page, "GLS");
  await expect(country).toBeFocused();
  await expect(country).toHaveAccessibleDescription(/Fill in this field/);
  expect(server.calls).toEqual([]);

  await page.keyboard.type("Slo");
  await expect(country).toHaveValue("SK");
  for (const value of ["100000001", "me@example.test", "secret", "My shop"]) {
    await page.keyboard.press("Tab");
    await page.keyboard.type(value);
  }
  await expectAccessible(page, "form with a country");
  server.refuse = {
    call: "PUT account",
    answer: problem(422, "invalid_carrier_account", { field: "country" }),
  };
  await page.keyboard.press("Enter");
  await expect(country).toBeFocused();
  await expect(country).toHaveAccessibleDescription(/do not belong/);

  server.refuse = undefined;
  await page.keyboard.type("Hun");
  await saveAndCheck(page, "GLS");
  await expect(button(page, "Switch on", "GLS")).toBeFocused();
  expect(server.calls.at(-2)).toEqual({
    shop: "a",
    call: "PUT account gls",
    body: {
      settings: {
        country: "HU",
        client_number: "100000001",
        username: "me@example.test",
        password: "secret",
        sender_label: "My shop",
      },
    },
  });
});

test("InPost is set up by keyboard, with the usual size of a parcel", async ({ page }) => {
  const server = await open(page);
  await expect(row(page, "InPost")).toContainText("Poland");
  await button(page, "Set up", "InPost").press("Enter");
  await expect(row(page, "InPost").getByLabel("Organization number")).toBeFocused();
  await page.keyboard.type("1001");
  await page.keyboard.press("Tab");
  await page.keyboard.type("secret");
  await page.keyboard.press("Tab");
  await page.keyboard.type("B");
  await expect(row(page, "InPost").getByLabel("Usual parcel size")).toHaveValue("B");
  await expectAccessible(page, "form with a parcel size");
  await saveAndCheck(page, "InPost");
  await expect(button(page, "Switch on", "InPost")).toBeFocused();
  expect(server.calls.at(-2)).toEqual({
    shop: "a",
    call: "PUT account inpost",
    body: { settings: { organization_id: "1001", token: "secret", parcel_size: "B" } },
  });
});

test("DPD is set up by keyboard and says which contract it is for", async ({ page }) => {
  const server = await open(page);
  await expect(row(page, "DPD")).toContainText("contract with DPD in Czechia");
  await button(page, "Set up", "DPD").press("Enter");
  await expect(row(page, "DPD").getByLabel("API key")).toBeFocused();
  for (const value of ["secret", "12345678901", "2001"]) {
    await page.keyboard.type(value);
    await page.keyboard.press("Tab");
  }
  await saveAndCheck(page, "DPD");
  await expect(button(page, "Switch on", "DPD")).toBeFocused();
  expect(server.calls.at(-2)).toEqual({
    shop: "a",
    call: "PUT account dpd_cz",
    body: { settings: { api_key: "secret", customer_number: "12345678901", address_id: "2001" } },
  });
});

test("Balíkovna is set up by keyboard and says what the check does not prove", async ({ page }) => {
  const server = await open(page);
  const post = row(page, "Balíkovna");
  await expect(post).toContainText("not tried it with a real account");
  await button(page, "Set up", "Balíkovna").press("Enter");
  await expect(post.getByLabel("Api-Token")).toBeFocused();
  await expect(post).toContainText("a mistake shows with the first label");
  for (const value of [
    "token",
    "secret",
    "1112223334",
    "U219",
    "28002",
    "1",
    "Dob",
    "2000145399/0800",
  ]) {
    await page.keyboard.type(value);
    await page.keyboard.press("Tab");
  }
  await expect(post.getByLabel("Cash on delivery in your contract")).toHaveValue("DU");
  await expectAccessible(page, "form of Balíkovna");
  await saveAndCheck(page, "Balíkovna");
  await expect(button(page, "Switch on", "Balíkovna")).toBeFocused();
  expect(server.calls.at(-2)).toEqual({
    shop: "a",
    call: "PUT account balikovna",
    body: {
      settings: {
        api_token: "token",
        secret_key: "secret",
        contract_id: "1112223334",
        customer_id: "U219",
        post_code: "28002",
        location_number: "1",
        cod_service: "DU",
        cod_account: "2000145399/0800",
      },
    },
  });
});

async function fill(page: Page, of: string, values: Record<string, string>) {
  for (const [label, value] of Object.entries(values)) {
    await row(page, of).getByLabel(label).click();
    await page.keyboard.press("ControlOrMeta+a");
    await page.keyboard.type(value);
    await expect(row(page, of).getByLabel(label)).toHaveValue(value);
  }
}
const saveAndCheck = (page: Page, of: string) =>
  row(page, of).getByRole("button", { name: "Save and check" }).click();
const running = (m: Module, result: Result | null = "passed") =>
  Object.assign(m, {
    set_up: true,
    enabled: true,
    check: result && { result, at: "2026-12-24T08:00:00Z" },
    settings: { sender_label: "Old name" },
  });
function held() {
  let release = () => {};
  const until = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { until, release: () => release() };
}
const calls = (server: { calls: { call: string }[] }) => server.calls.map((c) => c.call);

test("a refused account is corrected with the button the message names", async ({ page }) => {
  await open(page);
  const packeta = row(page, "Packeta");
  await button(page, "Set up", "Packeta").click();
  await fill(page, "Packeta", { "API password": WRONG, Sender: "My shop" });
  await saveAndCheck(page, "Packeta");
  await expect(packeta.getByRole("alert")).toContainText("Packeta refused the account");
  await expect(packeta.getByRole("alert")).toContainText("Choose Change the account");
  await expect(packeta.getByText("Refused", { exact: true })).toBeVisible();
  await expect(button(page, "Switch on", "Packeta")).toHaveCount(0);
  await expect(packeta.getByRole("textbox")).toHaveCount(0);
  await expect(button(page, "Change the account", "Packeta")).toBeFocused();
  await expectAccessible(page, "refused account");
  await page.keyboard.press("Enter");
  await expect(packeta.getByLabel("API password")).toBeFocused();
  await expect(packeta.getByLabel("API password")).toHaveValue("");
  await expect(packeta.getByLabel("Sender")).toHaveValue("My shop");
  await fill(page, "Packeta", { "API password": GOOD });
  await saveAndCheck(page, "Packeta");
  await expect(button(page, "Switch on", "Packeta")).toBeFocused();
  await expect(packeta.getByRole("alert")).toHaveCount(0);
});

test("a carrier that does not answer reads differently and is checked again", async ({ page }) => {
  const server = await open(page);
  const ppl = row(page, "PPL");
  server.answers = "unreachable";
  await button(page, "Set up", "PPL").click();
  await fill(page, "PPL", {
    "Client ID": "shop-id",
    "Client secret": "good-secret",
    Sender: "My shop",
  });
  await saveAndCheck(page, "PPL");
  await expect(ppl.getByRole("alert")).toContainText("PPL could not be reached");
  await expect(ppl.getByRole("alert")).toContainText("in a few minutes");
  await expect(ppl.getByText("Not reachable", { exact: true })).toBeVisible();
  await expect(ppl.getByRole("textbox")).toHaveCount(0);
  await expect(button(page, "Check connection", "PPL")).toBeFocused();
  server.answers = "";
  await page.keyboard.press("Enter");
  await expect(ppl.getByRole("status")).toContainText("PPL accepts this account");
  await expect(button(page, "Switch on", "PPL")).toBeFocused();
  expect(calls(server)).toEqual(["PUT account ppl", "POST check ppl", "POST check ppl"]);
});

test("a value that cannot be right is explained at its field", async ({ page }) => {
  const server = await open(page);
  const password = row(page, "Packeta").getByLabel("API password");
  await button(page, "Set up", "Packeta").click();
  await saveAndCheck(page, "Packeta");
  await expect(password).toHaveAccessibleDescription(/Fill in this field/);
  await expect(password).toBeFocused();
  await fill(page, "Packeta", { "API password": GOOD.slice(2), Sender: "My shop" });
  await saveAndCheck(page, "Packeta");
  await expect(password).toHaveAccessibleDescription(/needed: 32\. Now there are 30/);
  expect(server.calls).toEqual([]);
  await fill(page, "Packeta", { "API password": GOOD.replace("0", "z") });
  await saveAndCheck(page, "Packeta");
  await expect(password).toHaveAccessibleDescription(/characters that do not belong there/);
  await expect(password).toBeFocused();
  await expect(page.getByRole("main")).not.toContainText("server:");
  expect(calls(server)).toEqual(["PUT account packeta"]);
  await page.keyboard.press("End");
  await page.keyboard.type("1");
  await expect(password).not.toHaveAccessibleDescription(/do not belong/);
});

test("a refused field gets the focus from the field Enter was pressed in", async ({ page }) => {
  const server = await open(page);
  const packeta = row(page, "Packeta");
  await button(page, "Set up", "Packeta").click();
  await page.keyboard.type(GOOD.replace("0", "z"));
  await page.keyboard.press("Tab");
  await page.keyboard.type("My shop");
  await page.keyboard.press("Enter");
  await expect(packeta.getByLabel("API password")).toHaveAccessibleDescription(/do not belong/);
  await expect(packeta.getByLabel("API password")).toBeFocused();
  await expect(packeta.getByLabel("Sender")).toHaveValue("My shop");
  expect(calls(server)).toEqual(["PUT account packeta"]);
});

test("a changed account keeps its secret, stays on and is checked at once", async ({ page }) => {
  const server = await open(page, { before: (shop) => running(shop.packeta) });
  server.stored["a packeta api_password"] = GOOD;
  const packeta = row(page, "Packeta");
  await button(page, "Change the account", "Packeta").click();
  await expect(packeta.getByLabel("API password")).toHaveValue("");
  await expect(packeta.getByLabel("API password")).toHaveAccessibleDescription(/empty to keep/);
  await expect(packeta.getByLabel("Sender")).toHaveValue("Old name");
  await fill(page, "Packeta", { Sender: "New name" });
  await saveAndCheck(page, "Packeta");
  await expect(packeta.getByLabel("Sender")).toHaveCount(0);
  await expect(packeta.getByText("On", { exact: true })).toBeVisible();
  expect(server.calls[0]?.body).toEqual({
    settings: { api_password: "", sender_label: "New name" },
  });
  expect(calls(server)).toEqual(["PUT account packeta", "POST check packeta"]);
});

test("switching off and disconnecting ask once and say what happens", async ({ page }) => {
  const server = await open(page, { before: (shop) => running(shop.packeta) });
  const dialog = page.getByRole("alertdialog").or(page.getByRole("dialog"));
  await button(page, "Switch off", "Packeta").click();
  await expect(dialog).toContainText("open cart has to choose another delivery");
  await expect(dialog).toContainText("as long as Packeta has a working account");
  await expectAccessible(page, "switch off");
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await expect(dialog).toHaveCount(0);
  expect(server.calls).toEqual([]);
  await button(page, "Switch off", "Packeta").click();
  await dialog.getByRole("button", { name: "Switch off" }).click();
  await expect(button(page, "Switch on", "Packeta")).toBeFocused();
  await expect(row(page, "Packeta").getByText("Off", { exact: true })).toBeVisible();
  await button(page, "Switch on", "Packeta").click();
  await button(page, "Disconnect", "Packeta").click();
  await expect(dialog).toContainText("also switches Packeta off");
  await dialog.getByRole("button", { name: "Disconnect" }).click();
  await expect(row(page, "Packeta").getByText("Not set up", { exact: true })).toBeVisible();
  await expect(button(page, "Set up", "Packeta")).toBeFocused();
  expect(calls(server)).toEqual([
    "PUT enabled packeta",
    "PUT enabled packeta",
    "DELETE account packeta",
  ]);
});

test("payment methods show what they cover and their state, and lead to their settings", async ({
  page,
}) => {
  await open(page);
  const payments = page.getByRole("region", { name: "Payment methods" });
  await expect(payments.getByRole("listitem")).toHaveCount(8);
  await expect(row(page, "Online payment (Stripe)")).toContainText("On");
  await expect(row(page, "Bank transfer")).toContainText("Off");
  await expect(row(page, "Cash on delivery")).toContainText("Not set up");
  await expect(row(page, "Bank transfer")).toContainText(
    "Countries: the whole EU. Currencies: CZK, EUR, PLN.",
  );
  await expect(row(page, "Packeta")).toContainText("Countries: Czechia, Slovakia.");
  const setUps = payments.getByRole("button", { name: /^Set up: / });
  await expect(setUps).toHaveCount(5);
  await expect(setUps.first()).toHaveAccessibleName("Set up: PayU");
  await expect(setUps.nth(1)).toHaveAccessibleName("Set up: TatraPay");
  await expect(setUps.nth(2)).toHaveAccessibleName("Set up: PayPal");
  await expect(setUps.last()).toHaveAccessibleName("Set up: GoPay");
  await expect(
    payments.getByRole("link", { name: /Payment settings.*Bank transfer/ }),
  ).toHaveAttribute("href", "/settings/payments");
});

const ALL = "Card, Apple Pay, Google Pay, BLIK, Przelewy24";
const offers = (page: Page) => row(page, "Online payment (Stripe)").getByRole("listitem");

test("the row of Stripe says what the account offers and what to do about the rest", async ({
  page,
}) => {
  const server = await open(page);
  await expect(row(page, "Online payment (Stripe)")).toContainText("On");
  await expect(offers(page)).toHaveCount(0);
  const reported = { card_payments: "active", blik_payments: "pending" };
  server.stripe = { ready: true, capabilities: reported };
  await page.reload();
  await expect(offers(page)).toHaveText([
    /^OfferedCard, Apple Pay, Google Pay *Apple Pay and Google Pay follow your cards/,
    /^Waiting for StripeBLIK.*Look at Stripe/,
    /^Not offeredPrzelewy24.*Switch it on at Stripe/,
  ]);
  const zloty = "BLIK and Przelewy24 show only for prices in zloty";
  await expect(offers(page).filter({ hasText: zloty })).toHaveCount(0);
  const settings = page.getByRole("link", { name: "Payment methods at Stripe" });
  await page.getByRole("link", { name: /Payment settings.*Stripe/ }).focus();
  await page.keyboard.press("Shift+Tab");
  await expect(settings).toBeFocused();
  await expect(settings).toHaveAttribute(
    "href",
    "https://dashboard.stripe.com/settings/payment_methods",
  );
  await expect(row(page, "Bank transfer").getByRole("listitem")).toHaveCount(0);
  await expectAccessible(page, "what Stripe offers");

  server.stripe = { ready: true, capabilities: { ...reported, blik_payments: "active" } };
  await page.reload();
  await expect(offers(page).first()).toContainText(zloty);
});

test("what Stripe did not say is never shown as offered", async ({ page }) => {
  const server = await open(page);
  for (const [stripe, fails, said] of [
    [{ ready: true, capabilities: {} }, false, `Not known${ALL}`],
    [null, true, `Not known${ALL}`],
    [{ ready: false, capabilities: { blik_payments: "active" } }, false, `Not offered yet${ALL}`],
  ] as const) {
    server.stripe = stripe;
    server.stripeFails = fails;
    await page.reload();
    await expect(offers(page)).toHaveCount(1, { timeout: 20_000 });
    await expect(offers(page)).toContainText(said);
  }
});

for (const [lang, name, said] of [
  ["cs", "Online platba (Stripe)", "Zapněte ji u Stripe"],
  ["sk", "Online platba (Stripe)", "Zapnite ju v Stripe"],
] as const)
  test(`what Stripe offers reads in ${lang} on a phone`, async ({ page }) => {
    await page.setViewportSize({ width: 360, height: 800 });
    const server = await open(page, { lang });
    server.stripe = { ready: true, capabilities: { card_payments: "active" } };
    await page.reload();
    await expect(row(page, name)).toContainText(said);
    expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBe(360);
    await expectAccessible(page, `what Stripe offers, ${lang}`);
  });

test("a payment method switched off in its settings reads Off after going back", async ({
  page,
}) => {
  await open(page, {
    before: (shop) => {
      shop.bank_transfer.enabled = true;
    },
  });
  const transfer = row(page, "Bank transfer");
  await expect(transfer.getByText("On", { exact: true })).toBeVisible();
  await transfer.getByRole("link").click();
  const offered = page.getByRole("switch", { name: /Bank transfer/ });
  await expect(offered).toBeEnabled();
  await offered.press("Space");
  await expect(offered).not.toBeChecked();
  await expect(offered).toBeEnabled();
  await page.goBack();
  await expect(transfer.getByText("Off", { exact: true })).toBeVisible();
});

test("a shop from before says what is missing while its carriers stay on", async ({ page }) => {
  await open(page, {
    before: (shop) => {
      running(shop.packeta, null);
      shop.ppl.enabled = true;
    },
  });
  await expect(row(page, "Packeta").getByText("On", { exact: true })).toBeVisible();
  await expect(row(page, "Packeta").getByText("Not checked", { exact: true })).toBeVisible();
  await expect(row(page, "Packeta")).toContainText("customers can still choose it");
  await expect(row(page, "Packeta").getByRole("alert")).toHaveCount(0);
  await expect(row(page, "PPL").getByText("On", { exact: true })).toBeVisible();
  const alert = row(page, "PPL").getByRole("alert");
  await expect(alert).toContainText("PPL is on, but not set up");
  await expect(alert).toContainText("labels will fail");
  await expect(alert).toContainText("Set up the account or switch PPL off");
  await expect(button(page, "Set up", "PPL")).toBeVisible();
  await button(page, "Switch off", "PPL").click();
  await expect(page.getByText("as long as PPL has a working account")).toBeVisible();
  await expect(page.getByText("account stays saved")).toHaveCount(0);
  await page.getByRole("button", { name: "Switch off", exact: true }).click();
  await expect(alert).toHaveCount(0);
  await expect(button(page, "Set up", "PPL")).toBeVisible();
});

test("a refused account of a carrier that is on warns of failing labels and offers both ways out", async ({
  page,
}) => {
  const server = await open(page, { before: (shop) => running(shop.packeta) });
  const packeta = row(page, "Packeta");
  await button(page, "Change the account", "Packeta").click();
  await fill(page, "Packeta", { "API password": WRONG });
  await saveAndCheck(page, "Packeta");
  await expect(packeta.getByRole("alert")).toContainText("customers can still choose it");
  await expect(packeta.getByRole("alert")).toContainText("labels will fail");
  await expect(packeta.getByRole("alert")).toContainText("Correct the account or switch");
  await expect(packeta.getByText("On", { exact: true })).toBeVisible();
  await expect(button(page, "Switch off", "Packeta")).toBeVisible();
  await expect(button(page, "Change the account", "Packeta")).toBeVisible();
  expect(server.shop.packeta.enabled).toBe(true);
});

test("a check whose answer is lost shows what is true and saves nothing twice", async ({
  page,
}) => {
  const server = await open(page);
  const packeta = row(page, "Packeta");
  server.lose = "POST check";
  await button(page, "Set up", "Packeta").click();
  await fill(page, "Packeta", { "API password": GOOD, Sender: "My shop" });
  await saveAndCheck(page, "Packeta");
  await expect(packeta.getByRole("alert")).toContainText("connection");
  await expect(packeta.getByRole("status")).toContainText("accepts this account");
  await expect(packeta.getByRole("textbox")).toHaveCount(0);
  await expect(button(page, "Switch on", "Packeta")).toBeFocused();
  expect(calls(server)).toEqual(["PUT account packeta", "POST check packeta"]);
});

test("a save that never arrives keeps the form and what was typed", async ({ page }) => {
  const server = await open(page);
  const packeta = row(page, "Packeta");
  server.lose = "PUT account";
  await button(page, "Set up", "Packeta").click();
  await fill(page, "Packeta", { "API password": GOOD, Sender: "My shop" });
  await saveAndCheck(page, "Packeta");
  await expect(packeta.getByRole("alert")).toContainText("connection");
  await expect(packeta.getByLabel("API password")).toHaveValue(GOOD);
  await expect(packeta.getByLabel("Sender")).toHaveValue("My shop");
  expect(calls(server)).toEqual(["PUT account packeta"]);
});

test("an answer for one carrier does not hide what happened to the others", async ({ page }) => {
  const server = await open(page, {
    before: (shop) => {
      running(shop.packeta);
      running(shop.ppl);
    },
  });
  const [checked, reloaded] = [held(), held()];
  server.holds["POST check ppl"] = checked.until;
  await button(page, "Check connection", "PPL").click();
  server.holds.GET = reloaded.until;
  await button(page, "Disconnect", "Packeta").click();
  await page.getByRole("button", { name: "Disconnect", exact: true }).click();
  await expect(row(page, "Packeta").getByText("Not set up", { exact: true })).toBeVisible();
  server.shop.stripe.enabled = false;
  checked.release();
  await expect(row(page, "PPL").getByRole("status")).toContainText("accepts this account");
  reloaded.release();
  await expect(
    row(page, "Online payment (Stripe)").getByText("Off", { exact: true }),
  ).toBeVisible();
  await expect(row(page, "Packeta").getByText("Not set up", { exact: true })).toBeVisible();
  await expect(button(page, "Set up", "Packeta")).toBeVisible();
});

test("staff without the right see the state from the old address and change nothing", async ({
  page,
}) => {
  await open(page, {
    role: "staff",
    at: "/settings/carriers",
    before: (shop) => running(shop.packeta),
  });
  await expect(page).toHaveURL(/\/settings\/modules$/);
  await expect(row(page, "Packeta").getByText("On", { exact: true })).toBeVisible();
  await expect(page.getByRole("main")).toContainText("Only owners and admins");
  await expect(page.getByRole("main").getByRole("button")).toHaveCount(0);
  await expect(
    page.getByRole("navigation").getByRole("link", { name: "Carriers and payments" }),
  ).toBeVisible();
});

test("a save that ends after a switch to another shop stays in its own shop", async ({ page }) => {
  const server = await open(page);
  const { until, release } = held();
  await button(page, "Set up", "Packeta").click();
  await fill(page, "Packeta", { "API password": GOOD, Sender: "Shop A" });
  server.holds["PUT account packeta"] = until;
  await saveAndCheck(page, "Packeta");
  await expect.poll(() => calls(server)).toEqual(["PUT account packeta"]);
  await page.getByRole("button", { name: /Shop A/ }).click();
  await page.getByRole("menuitem", { name: /Shop B/ }).click();
  await expect(page.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
  await page.goBack();
  await expect(row(page, "Packeta").getByText("Not set up", { exact: true })).toBeVisible();
  release();
  await expect.poll(() => calls(server)).toEqual(["PUT account packeta", "POST check packeta"]);
  expect(server.calls.map((c) => c.shop)).toEqual(["a", "a"]);
  await expect(row(page, "Packeta").getByText("Not set up", { exact: true })).toBeVisible();
});

test("while the carrier is asked the page says so and nothing else", async ({ page }) => {
  const server = await open(page);
  const packeta = row(page, "Packeta");
  const [stored, asked] = [held(), held()];
  server.holds["PUT account packeta"] = stored.until;
  server.holds["POST check packeta"] = asked.until;
  await button(page, "Set up", "Packeta").click();
  await fill(page, "Packeta", { "API password": GOOD, Sender: "My shop" });
  await saveAndCheck(page, "Packeta");
  await packeta.getByLabel("Sender").press("Enter");
  stored.release();
  await expect(packeta.getByRole("status")).toContainText("Checking the connection with Packeta");
  await expect(packeta).not.toContainText("Nobody has checked");
  await expect(button(page, "Check connection", "Packeta")).toBeDisabled();
  asked.release();
  await expect(packeta.getByRole("status")).toContainText("accepts this account");
  expect(calls(server)).toEqual(["PUT account packeta", "POST check packeta"]);
});

test("a step refused because a colleague changed the account shows the present state", async ({
  page,
}) => {
  const server = await open(page, {
    before: (shop) => Object.assign(running(shop.packeta), { enabled: false }),
  });
  await expect(button(page, "Switch on", "Packeta")).toBeVisible();
  server.shop.packeta.check = null;
  await button(page, "Switch on", "Packeta").click();
  await expect(row(page, "Packeta").getByRole("alert")).toContainText("Check the connection");
  await expect(row(page, "Packeta").getByText("Not checked", { exact: true })).toBeVisible();
  await expect(button(page, "Check connection", "Packeta")).toBeVisible();
  await expect(page.getByRole("main")).not.toContainText("server:");
});

test("typed values survive a failed reload of the page's data", async ({ page, context }) => {
  const server = await open(page);
  await button(page, "Set up", "Packeta").click();
  await fill(page, "Packeta", { "API password": GOOD, Sender: "My shop" });
  server.refuse = { call: "GET", answer: problem(409, "refused") };
  const reload = page.waitForResponse((r) => r.url().endsWith("/admin/v1/modules"));
  await page.clock.install();
  await page.clock.fastForward(60_000);
  await context.setOffline(true);
  await context.setOffline(false);
  expect((await reload).status()).toBe(409);
  await page.clock.runFor(1000);
  await expect(row(page, "Packeta").getByLabel("API password")).toHaveValue(GOOD);
  await expect(row(page, "Packeta").getByLabel("Sender")).toHaveValue("My shop");
});

for (const [lang, name, setUp, switchOff, condition] of [
  ["cs", "Zásilkovna (Packeta)", "Nastavit", "Vypnout", "funkční účet"],
  ["sk", "Packeta", "Nastaviť", "Vypnúť", "funkčný účet"],
  ["en", "Packeta", "Set up", "Switch off", "working account"],
] as const)
  test(`the page and its form fit a phone and pass axe in ${lang}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, { lang, before: (shop) => running(shop.ppl, "refused") });
    await button(page, setUp, name).click();
    await expect(row(page, name).getByRole("textbox")).toHaveCount(2);
    await expect(page.getByRole("main")).not.toContainText(/undefined|modules\./);
    const wide = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(wide).toBeLessThanOrEqual(0);
    await expectAccessible(page, `carriers on a phone, ${lang}`);
    await button(page, switchOff, "PPL").click();
    await expect(page.getByRole("dialog").or(page.getByRole("alertdialog"))).toContainText(
      condition,
    );
  });

test("the shipping methods say that a carrier is off and lead to it", async ({ page }) => {
  await open(page, { at: "/settings/shipping", before: (shop) => running(shop.ppl) });
  const method = (kind: string) => page.getByRole("row").filter({ hasText: `By ${kind}` });
  await expect(method("packeta_pickup")).toContainText("Not offered");
  await expect(method("packeta_pickup")).toContainText("Packeta is switched off");
  await expect(method("ppl")).toContainText("Offered");
  await expect(method("ppl")).not.toContainText("switched off");
  await expect(method("personal_pickup")).not.toContainText("switched off");
  await expectAccessible(page, "shipping methods");
  await method("packeta_pickup").getByRole("link", { name: "Go to Packeta" }).click();
  await expect(page).toHaveURL(/\/settings\/modules#module-packeta$/);
  await expect(page.getByRole("heading", { name: "Packeta", exact: true })).toBeFocused();
});

for (const [lang, state, words] of [
  ["cs", "Nenabízí se", "InPost bere jen objednávky v PLN"],
  ["sk", "Neponúka sa", "InPost berie len objednávky v PLN"],
  ["en", "Not offered", "InPost takes orders in PLN only"],
] as const)
  test(`a market in another currency is not offered InPost and says why, in ${lang}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    const before = (shop: Shop) => {
      running(shop.inpost);
      running(shop.ppl);
    };
    await open(page, { at: "/settings/shipping", lang, before });
    const method = (kind: string) => page.getByRole("row").filter({ hasText: `By ${kind}` });
    await expect(method("inpost_address")).toContainText(state);
    await expect(method("inpost_address")).toContainText(words);
    await expect(method("ppl")).not.toContainText(state);
    await expect(method("ppl")).not.toContainText("PLN");
    await expectAccessible(page, `InPost in another currency, ${lang}`);
  });

test("the shipping methods claim nothing before the state of the carriers is known", async ({
  page,
}) => {
  const read = held();
  const server = await open(page, { at: "/settings/modules" });
  server.holds.GET = read.until;
  await page.goto("/settings/shipping");
  const method = (kind: string) => page.getByRole("row").filter({ hasText: `By ${kind}` });
  await expect(method("personal_pickup")).toContainText("Offered");
  await expect(method("packeta_pickup")).toContainText("Loading");
  await expect(method("packeta_pickup")).not.toContainText("Offered");
  server.refuse = { call: "GET", answer: problem(409, "refused") };
  read.release();
  await expect(method("packeta_pickup")).toContainText("Not known");
  await expect(method("packeta_pickup")).not.toContainText("Offered");
  await expect(page.getByRole("alert")).toContainText("which carriers are switched on");
  await expectAccessible(page, "carriers not known");
  server.refuse = undefined;
  await page.getByRole("alert").getByRole("button", { name: "Try again" }).click();
  await expect(method("packeta_pickup")).toContainText("Packeta is switched off");
  await expect(page.getByRole("alert")).toHaveCount(0);
});

const inCurrency = (page: Page, currency: string, label: string) =>
  row(page, "PayU")
    .getByRole("group", { name: currency })
    .getByRole("textbox", { name: label, exact: true })
    .or(
      row(page, "PayU").getByRole("group", { name: currency }).getByLabel(label, { exact: true }),
    );

test("a shop sets up PayU by keyboard, currency by currency, and learns what is not proven", async ({
  page,
}) => {
  const state = await open(page);
  const payu = row(page, "PayU");
  await expect(payu).toContainText("Customers cannot choose PayU yet");
  await expect(payu).toContainText("not tried with a real PayU account");
  await button(page, "Set up", "PayU").focus();
  await page.keyboard.press("Enter");
  await expect(inCurrency(page, "EUR", "POS ID")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(inCurrency(page, "EUR", "POS ID")).toHaveAccessibleDescription(/at least one/);
  await page.keyboard.type("145227");
  await page.keyboard.press("Enter");
  await expect(inCurrency(page, "EUR", "Client secret")).toBeFocused();
  await page.keyboard.type(GOOD);
  await page.keyboard.press("Tab");
  await page.keyboard.type(GOOD);
  await page.keyboard.press("Enter");
  await expect(payu.getByRole("status")).toContainText("PayU accepts these keys");
  await expect(payu).toContainText("The second key and the currency");
  await expect(button(page, "Switch on", "PayU")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(payu.getByRole("status")).toContainText("customers cannot choose it yet");
  await expect(payu.getByRole("link")).toHaveCount(0);
  expect(state.shop.payu.settings).toEqual({ eur_pos_id: "145227" });
  expect(state.shop.stripe).toEqual(newShop().stripe);
});

test("PayU's refusal names the currency, and only its keys are typed again", async ({ page }) => {
  const state = await open(page);
  const payu = row(page, "PayU");
  await button(page, "Set up", "PayU").click();
  for (const [currency, id, key] of [
    ["EUR", "1", GOOD],
    ["CZK", "2", WRONG],
  ] as const) {
    await inCurrency(page, currency, "POS ID").fill(id);
    await inCurrency(page, currency, "Client secret").fill(key);
    await inCurrency(page, currency, "Second key").fill(GOOD);
  }
  await payu.getByRole("button", { name: "Save and check" }).click();
  await expect(payu).toContainText("PayU refused the point of sale for CZK");
  await expect(button(page, "Switch on", "PayU")).toHaveCount(0);

  await button(page, "Change the account", "PayU").click();
  await expect(inCurrency(page, "EUR", "Second key")).toHaveAccessibleDescription(/not shown/);
  await expect(inCurrency(page, "PLN", "Second key")).not.toHaveAccessibleDescription(/not shown/);
  await inCurrency(page, "EUR", "POS ID").fill("9");
  await payu.getByRole("button", { name: "Save and check" }).click();
  await expect(inCurrency(page, "EUR", "Client secret")).toHaveAccessibleDescription(/Fill in/);
  await inCurrency(page, "EUR", "POS ID").fill("1");
  await inCurrency(page, "CZK", "Client secret").fill(GOOD);
  await payu.getByRole("button", { name: "Save and check" }).click();
  await expect(payu.getByRole("status")).toContainText("PayU accepts these keys");
  expect(state.stored["a payu czk_second_key"]).toBe(GOOD);
});

const withPayu = (state: Awaited<ReturnType<typeof open>>, ids: Record<string, string>) => {
  Object.assign(state.shop.payu.settings, ids);
  for (const id of Object.keys(ids))
    for (const key of ["client_secret", "second_key"])
      state.stored[`a payu ${id.replace("pos_id", key)}`] = GOOD;
};

test("an account is set up anew right after it was disconnected", async ({ page }) => {
  const server = await open(page, {
    before: ({ packeta }) => Object.assign(running(packeta), { account_version: "1" }),
  });
  await expect(button(page, "Disconnect", "Packeta")).toBeVisible();
  const read = held();
  server.holds.GET = read.until;
  await button(page, "Disconnect", "Packeta").click();
  await page.getByRole("button", { name: "Disconnect", exact: true }).click();
  await expect(button(page, "Set up", "Packeta")).toBeFocused();
  await page.keyboard.press("Enter");
  read.release();
  await row(page, "Packeta").getByLabel("API password").fill(GOOD);
  await row(page, "Packeta").getByLabel("Sender").fill("My shop");
  await row(page, "Packeta").getByRole("button", { name: "Save and check" }).click();
  await expect(row(page, "Packeta").getByRole("status")).toContainText("accepts this account");
});

test("PayU stays while a payment may still arrive, and the page says until when", async ({
  page,
}) => {
  const server = await open(page, {
    before: (shop) => Object.assign(shop.payu, { set_up: true, settings: { czk_pos_id: "1" } }),
  });
  const field = "2027-01-08T12:00:00+00:00";
  const answer = problem(409, "payu_open_payments", { field });
  server.refuse = { call: "DELETE account", answer };
  await button(page, "Disconnect", "PayU").click();
  await page.getByRole("button", { name: "Disconnect", exact: true }).click();
  const told = "when PayU has the result, Jan 8, 2027 at the latest";
  await expect(row(page, "PayU").getByRole("alert")).toContainText(told);
});

test("an old PayU form is refused and leaves what a colleague stored", async ({ page }) => {
  const state = await open(page, {
    before: (shop) => Object.assign(shop.payu, { set_up: true, account_version: "1" }),
  });
  withPayu(state, { eur_pos_id: "1", czk_pos_id: "2" });
  await page.reload();
  await button(page, "Change the account", "PayU").click();
  withPayu(state, { czk_pos_id: "3" });
  state.shop.payu.account_version = "2";
  await inCurrency(page, "CZK", "POS ID").fill("");
  const save = row(page, "PayU").getByRole("button", { name: "Save and check" });
  for (let again = 0; again < 2; again++) {
    await save.click();
    await expect(row(page, "PayU").getByRole("alert")).toContainText(
      "Somebody changed this account meanwhile",
    );
  }
  expect(state.shop.payu.settings).toEqual({ eur_pos_id: "1", czk_pos_id: "3" });
  await row(page, "PayU").getByRole("button", { name: "Cancel" }).click();
  await button(page, "Change the account", "PayU").click();
  await expect(inCurrency(page, "CZK", "POS ID")).toHaveValue("3");
  await inCurrency(page, "EUR", "Client secret").fill(OTHER);
  await save.click();
  await expect(row(page, "PayU").getByRole("status")).toContainText("PayU accepts these keys");
  expect(state.calls.findLast((c) => c.call.startsWith("PUT"))?.body).toEqual({
    settings: { eur_pos_id: "1", eur_client_secret: OTHER, eur_second_key: "" },
    account_version: "2",
  });
});

test("emptying a stored POS ID removes its currency, whatever is typed in its keys", async ({
  page,
}) => {
  const state = await open(page, {
    before: (shop) => Object.assign(shop.payu, { set_up: true }),
  });
  withPayu(state, { eur_pos_id: "1", czk_pos_id: "2" });
  await page.reload();
  const save = row(page, "PayU").getByRole("button", { name: "Save and check" });
  await button(page, "Change the account", "PayU").click();
  await inCurrency(page, "PLN", "Client secret").fill(GOOD);
  await save.click();
  await expect(inCurrency(page, "PLN", "POS ID")).toHaveAccessibleDescription(/Fill in/);
  await inCurrency(page, "PLN", "Client secret").fill("");
  await inCurrency(page, "CZK", "Client secret").fill("half");
  await inCurrency(page, "CZK", "POS ID").fill("");
  await inCurrency(page, "EUR", "POS ID").fill("");
  await save.click();
  await expect(inCurrency(page, "EUR", "POS ID")).toHaveAccessibleDescription(/at least one/);
  await inCurrency(page, "EUR", "POS ID").fill("1");
  await save.click();
  await expect(row(page, "PayU").getByRole("status")).toContainText("PayU accepts these keys");
  expect(state.shop.payu.settings).toEqual({ eur_pos_id: "1" });
});

for (const [lang, setUp, unavailable] of [
  ["cs", "Nastavit", "zatím nemohou vybrat"],
  ["sk", "Nastaviť", "zatiaľ nemôžu vybrať"],
  ["en", "Set up", "cannot choose PayU yet"],
] as const)
  test(`PayU's form fits a phone and passes axe in ${lang}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, { lang });
    await expect(row(page, "PayU")).toContainText(unavailable);
    await button(page, setUp, "PayU").click();
    for (const name of ["EUR", "CZK", "PLN"])
      await expect(row(page, "PayU").getByRole("group", { name, exact: true })).toBeVisible();
    await expect(page.getByRole("main")).not.toContainText(/undefined|modules\.|{{/);
    const wide = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(wide).toBeLessThanOrEqual(0);
    await expectAccessible(page, `PayU on a phone, ${lang}`);
  });

test("a shop sets up TatraPay by keyboard and reads which banks its contract has", async ({
  page,
}) => {
  const state = await open(page);
  const tatrapay = row(page, "TatraPay");
  await expect(tatrapay).toContainText("Customers cannot choose TatraPay yet");
  await expect(tatrapay).toContainText("Countries: Slovakia. Currencies: EUR.");
  await button(page, "Set up", "TatraPay").focus();
  await page.keyboard.press("Enter");
  await expect(tatrapay.getByLabel("Client ID")).toBeFocused();
  await page.keyboard.type("l7demo");
  await page.keyboard.press("Tab");
  await page.keyboard.type(GOOD);
  await page.keyboard.press("Enter");
  await expect(tatrapay.getByRole("status")).toContainText(
    "Your contract allows payments from: Slovenská sporiteľňa, Tatra banka.",
  );
  await expect(button(page, "Switch on", "TatraPay")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(tatrapay.getByRole("status")).toContainText("customers cannot choose it yet");
  expect(state.shop.tatrapay.settings).toEqual({ client_id: "l7demo" });
  expect(state.shop.payu).toEqual(newShop().payu);
});

test("once customers can pay with TatraPay, the merchant reads what it needs and what to expect", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, {
    before: ({ tatrapay }) => {
      tatrapay.open_to_customers = true;
      tatrapay.return_url = "https://api.shop.example/webhooks/tatrapay/return";
    },
  });
  const tatrapay = row(page, "TatraPay");
  await expect(tatrapay).toContainText("add exactly this return address");
  await expect(tatrapay).toContainText("https://api.shop.example/webhooks/tatrapay/return");
  await expect(tatrapay).toContainText("late payment and return it by hand");
  await expect(tatrapay).toContainText("stays among the unmatched payments");
  await expect(tatrapay).not.toContainText("cannot choose TatraPay yet");
  await expect(row(page, "PayU")).not.toContainText("return address");
  const wide = await page.evaluate(
    () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
  );
  expect(wide).toBeLessThanOrEqual(0);
  await expectAccessible(page, "TatraPay open to customers on a phone");
});

test("TatraPay tells refused keys from a contract without bank transfers", async ({ page }) => {
  await open(page);
  const tatrapay = row(page, "TatraPay");
  await button(page, "Set up", "TatraPay").click();
  await tatrapay.getByLabel("Client ID").fill("l7demo");
  await tatrapay.getByLabel("Client secret").fill(WRONG);
  await tatrapay.getByRole("button", { name: "Save and check" }).click();
  await expect(tatrapay).toContainText("TatraPay refused the account");
  await expect(tatrapay).toContainText("copy the Client ID and the Client secret again");
  await button(page, "Change the account", "TatraPay").click();
  await tatrapay.getByLabel("Client ID").fill(CARDS_ONLY);
  await tatrapay.getByLabel("Client secret").fill(GOOD);
  await tatrapay.getByRole("button", { name: "Save and check" }).click();
  await expect(tatrapay).toContainText("but not for bank transfers");
  await expect(tatrapay).toContainText("Ask Tatra banka to add bank transfers");
  await expect(button(page, "Switch on", "TatraPay")).toHaveCount(0);
});

test("a shop sets up PayPal by keyboard, and disconnecting says what may stay there", async ({
  page,
}) => {
  const state = await open(page);
  const paypal = row(page, "PayPal");
  await expect(paypal).toContainText("Customers cannot choose PayPal yet");
  await expect(paypal).toContainText("Forints are not possible");
  await button(page, "Set up", "PayPal").focus();
  await page.keyboard.press("Enter");
  await expect(paypal.getByLabel("Client ID")).toBeFocused();
  await page.keyboard.type("shop");
  await page.keyboard.press("Tab");
  await page.keyboard.type(GOOD);
  await page.keyboard.press("Enter");
  await expect(paypal.getByRole("status")).toContainText("PayPal accepts these keys");
  await expect(button(page, "Switch on", "PayPal")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(paypal.getByRole("status")).toContainText("customers cannot choose it yet");
  expect(state.shop.paypal.settings).toEqual({ client_id: "shop" });

  const disconnect = async () => {
    await button(page, "Disconnect", "PayPal").click();
    await page.getByRole("button", { name: "Disconnect", exact: true }).click();
    await expect(button(page, "Set up", "PayPal")).toBeFocused();
  };
  const stays = paypal.getByText("may still be in your app at PayPal under Webhooks");
  state.addressLeft = true;
  await disconnect();
  await expect(stays).toBeVisible();
  await expectAccessible(page, "an address may stay at PayPal");
  await page.keyboard.press("Enter");
  await paypal.getByLabel("Client ID").fill("shop");
  await paypal.getByLabel("Client secret").fill(GOOD);
  await paypal.getByRole("button", { name: "Save and check" }).click();
  await expect(paypal.getByRole("status")).toContainText("PayPal accepts these keys");
  await expect(stays).toHaveCount(0);
  state.addressLeft = false;
  await disconnect();
  await expect(stays).toHaveCount(0);
});

test("once customers can pay with PayPal, its row no longer says they cannot", async ({ page }) => {
  await open(page, {
    before: ({ paypal }) => {
      paypal.open_to_customers = true;
    },
  });
  const paypal = row(page, "PayPal");
  await expect(paypal).toContainText("not tried with a real PayPal account yet");
  await expect(paypal).toContainText("Countries: Czechia, Poland, Slovakia.");
  await expect(paypal).not.toContainText("cannot choose PayPal yet");
});

test("PayPal tells refused keys from an app without room for our address", async ({ page }) => {
  await open(page);
  const paypal = row(page, "PayPal");
  await button(page, "Set up", "PayPal").click();
  await paypal.getByLabel("Client ID").fill("shop");
  await paypal.getByLabel("Client secret").fill(WRONG);
  await paypal.getByRole("button", { name: "Save and check" }).click();
  await expect(paypal).toContainText("PayPal refused the keys");
  await expect(paypal).toContainText("Keys from Sandbox do not work here");
  await button(page, "Change the account", "PayPal").click();
  await paypal.getByLabel("Client ID").fill(FULL_APP);
  await paypal.getByLabel("Client secret").fill(GOOD);
  await paypal.getByRole("button", { name: "Save and check" }).click();
  await expect(paypal).toContainText("has no room for our address");
  await expect(paypal).toContainText("Delete one you do not need under Webhooks");
  await expect(button(page, "Switch on", "PayPal")).toHaveCount(0);
});

for (const [lang, setUp, unavailable] of [
  ["cs", "Nastavit", "zatím nemohou vybrat"],
  ["sk", "Nastaviť", "zatiaľ nemôžu vybrať"],
  ["en", "Set up", "cannot choose TatraPay yet"],
] as const)
  test(`TatraPay's form fits a phone and passes axe in ${lang}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, { lang });
    await expect(row(page, "TatraPay")).toContainText(unavailable);
    await button(page, setUp, "TatraPay").click();
    await expect(row(page, "TatraPay").getByRole("textbox")).toHaveCount(2);
    await expect(page.getByRole("main")).not.toContainText(/undefined|modules\.|{{/);
    const wide = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(wide).toBeLessThanOrEqual(0);
    await expectAccessible(page, `TatraPay on a phone, ${lang}`);
  });

for (const [lang, setUp, unavailable] of [
  ["cs", "Nastavit", "zatím nemohou vybrat"],
  ["sk", "Nastaviť", "zatiaľ nemôžu vybrať"],
  ["en", "Set up", "cannot choose PayPal yet"],
] as const)
  test(`PayPal's form fits a phone and passes axe in ${lang}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, { lang });
    await expect(row(page, "PayPal")).toContainText(unavailable);
    await button(page, setUp, "PayPal").click();
    await expect(row(page, "PayPal").getByRole("textbox")).toHaveCount(2);
    await expect(page.getByRole("main")).not.toContainText(/undefined|modules\.|{{/);
    const wide = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(wide).toBeLessThanOrEqual(0);
    await expectAccessible(page, `PayPal on a phone, ${lang}`);
  });

test("a shop sets up Besteron by keyboard and ticks the methods of its contract", async ({
  page,
}) => {
  const state = await open(page);
  const besteron = row(page, "Besteron");
  const tick = (name: string) => besteron.getByRole("checkbox", { name, exact: true });
  await expect(besteron).toContainText("Countries: Slovakia, Czechia. Currencies: EUR, CZK.");
  await button(page, "Set up", "Besteron").focus();
  await page.keyboard.press("Enter");
  await expect(besteron.getByLabel("Client ID (CID)")).toBeFocused();
  await page.keyboard.type("123456");
  await page.keyboard.press("Tab");
  await page.keyboard.type(GOOD);
  await page.keyboard.press("Tab");
  await page.keyboard.type(OTHER);
  await page.keyboard.press("Enter");
  await expect(tick("Tatra banka")).toBeFocused();
  await expect(
    besteron.getByRole("group", { name: "Payment methods in your contract" }),
  ).toHaveAccessibleDescription("Fill in this field.");
  expect(calls(state)).toEqual([]);
  await page.keyboard.press("Space");
  await tick("Card").focus();
  await page.keyboard.press("Space");
  await besteron.getByRole("button", { name: "Save and check" }).focus();
  await page.keyboard.press("Enter");
  await expect(besteron.getByRole("status")).toContainText("check your ticks yourself");
  await expect(button(page, "Switch on", "Besteron")).toBeFocused();
  await page.keyboard.press("Enter");
  await expect.poll(() => state.shop.besteron.enabled).toBe(true);
  expect(state.shop.besteron.settings).toEqual({ client_id: "123456", methods: "TATRSKBX,CARD" });
  await button(page, "Change the account", "Besteron").click();
  await expect(tick("Tatra banka")).toBeChecked();
  await expect(tick("Fio banka")).not.toBeChecked();
});

test("Besteron's refusal names the key to copy again", async ({ page }) => {
  await open(page);
  const besteron = row(page, "Besteron");
  await button(page, "Set up", "Besteron").click();
  await besteron.getByLabel("Client ID (CID)").fill("123456");
  await besteron.getByLabel("Payment Key").fill(GOOD);
  await besteron.getByLabel("API Key").fill(WRONG);
  await besteron.getByText("Card", { exact: true }).click();
  await saveAndCheck(page, "Besteron");
  await expect(besteron).toContainText("Besteron refused the API Key");
  await expect(besteron).toContainText("copy the Client ID and the API Key again");
  await expect(button(page, "Switch on", "Besteron")).toHaveCount(0);
});

for (const [lang, change, notes] of [
  ["cs", "Změnit účet", "do 15 minut"],
  ["sk", "Zmeniť účet", "do 15 minút"],
  ["en", "Change the account", "within 15 minutes"],
] as const)
  test(`Besteron open to customers fits a phone and passes axe in ${lang}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, {
      lang,
      before: ({ besteron }) => {
        const settings = { client_id: "123456", methods: "TATRSKBX,CARD" };
        Object.assign(running(besteron), { open_to_customers: true, settings });
      },
    });
    await expect(row(page, "Besteron")).toContainText(notes);
    await button(page, change, "Besteron").click();
    await expect(row(page, "Besteron").getByRole("checkbox")).toHaveCount(16);
    await expect(page.getByRole("main")).not.toContainText(/undefined|modules\.|{{/);
    const wide = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(wide).toBeLessThanOrEqual(0);
    await expectAccessible(page, `Besteron on a phone, ${lang}`);
  });

test("a shop sets up GoPay by keyboard and reads what the check could not find out", async ({
  page,
}) => {
  const state = await open(page);
  const gopay = row(page, "GoPay");
  await expect(gopay).toContainText("Customers cannot choose GoPay yet");
  await expect(gopay).toContainText("no payment was ever made with it");
  await expect(gopay).toContainText("Countries: Czechia, Slovakia. Currencies: CZK, EUR.");
  await button(page, "Set up", "GoPay").focus();
  await page.keyboard.press("Enter");
  await expect(gopay.getByLabel("GoID")).toBeFocused();
  for (const value of ["8123456789", "1000000001", GOOD]) {
    await page.keyboard.type(value);
    if (value !== GOOD) await page.keyboard.press("Tab");
  }
  await page.keyboard.press("Enter");
  await expect(gopay.getByRole("status")).toContainText(
    "It does not tell us which payment methods and currencies you have enabled there.",
  );
  await expect(button(page, "Switch on", "GoPay")).toBeFocused();
  expect(state.shop.gopay.settings).toEqual({ goid: "8123456789", client_id: "1000000001" });
});

test("once customers can pay with GoPay, the merchant reads what to expect", async ({ page }) => {
  await page.setViewportSize({ width: 390, height: 844 });
  await open(page, {
    before: ({ gopay }) => {
      gopay.open_to_customers = true;
    },
  });
  const gopay = row(page, "GoPay");
  await expect(gopay).toContainText("make one real payment and return it");
  await expect(gopay).toContainText("the order waits a day after its deadline");
  await expect(gopay).not.toContainText("cannot choose GoPay yet");
  await expectAccessible(page, "GoPay open to customers on a phone");
});

test("GoPay tells wrong keys, a wrong GoID, missing rights and an unproved GoID apart", async ({
  page,
}) => {
  await open(page);
  const gopay = row(page, "GoPay");
  for (const [goid, secret, says, advice] of [
    ["8123456789", WRONG, "refused the Client ID or the Client Secret", "older keys may not"],
    ["8000000000", GOOD, "does not know this GoID", "copy the GoID again"],
    ["8000000403", GOOD, "but not for payments", "create and read payments in its API v4"],
    ["8000000404", GOOD, "Whether the GoID is right could not be found out", ""],
  ] as const) {
    await gopay.getByRole("button", { name: /^(Set up|Change the account): / }).click();
    await gopay.getByLabel("GoID").fill(goid);
    await gopay.getByLabel("Client ID").fill("1000000001");
    await gopay.getByLabel("Client Secret").fill(secret);
    await gopay.getByRole("button", { name: "Save and check" }).click();
    await expect(gopay).toContainText(says);
    await expect(gopay).toContainText(advice);
    await expect(button(page, "Switch on", "GoPay")).toHaveCount(advice ? 0 : 1);
  }
});

for (const [lang, setUp, unavailable] of [
  ["cs", "Nastavit", "zatím nemohou vybrat"],
  ["sk", "Nastaviť", "zatiaľ nemôžu vybrať"],
  ["en", "Set up", "cannot choose GoPay yet"],
] as const)
  test(`GoPay's form fits a phone and passes axe in ${lang}`, async ({ page }) => {
    await page.setViewportSize({ width: 390, height: 844 });
    await open(page, { lang });
    await expect(row(page, "GoPay")).toContainText(unavailable);
    await button(page, setUp, "GoPay").click();
    await expect(row(page, "GoPay").getByRole("textbox")).toHaveCount(3);
    await expect(page.getByRole("main")).not.toContainText(/undefined|modules\.|{{/);
    const wide = await page.evaluate(
      () => document.documentElement.scrollWidth - document.documentElement.clientWidth,
    );
    expect(wide).toBeLessThanOrEqual(0);
    await expectAccessible(page, `GoPay on a phone, ${lang}`);
  });
