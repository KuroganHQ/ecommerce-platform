import { expect, type Page, test } from "@playwright/test";
import {
  adminApi,
  createTenant,
  expectAccessible,
  run,
  signInByMail,
  signInOwner,
  sql,
  switchShop,
  tooWide,
  typeAt,
} from "./support";

const ofDemo = "tenant_id = (SELECT id FROM platform.tenants WHERE slug = 'demo')";
const known = `phone-order-${run}@example.test`;
const SKU = "LN-001-ZELENA-S";
const PAGE = "/orders/new";

let page: Page;

test.describe.configure({ mode: "serial" });
test.beforeAll(async ({ browser }) => {
  page = await signInOwner(browser);
  await expect(page.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
});
test.afterAll(async () => {
  await page.context().close();
});

const total = (on = page) => on.getByTestId("new-order-total");
const summary = (on = page) => on.getByRole("region", { name: "Summary" });
const create = (on = page) => summary(on).getByRole("button", { name: "Create order" });
const label = (name: string) => page.getByLabel(name, { exact: true });
const placed = (email: string) =>
  Number(sql(`SELECT count(*) FROM orders WHERE ${ofDemo} AND email = '${email}'`));
const settled = () => expect(summary().locator("dl")).toHaveAttribute("aria-busy", "false");

async function start(on = page) {
  await on.goto(PAGE);
  await expect(total(on)).toBeVisible();
}

async function addItem() {
  await page.getByRole("searchbox", { name: "Find a product by name or SKU" }).fill(SKU);
  await page.getByRole("button", { name: SKU }).click();
  await expect(page.getByLabel(/^Quantity: /)).toHaveValue("1");
}

async function person(email: string) {
  await label("Email").fill(email);
  await label("Name").fill("Jana Nováková");
  await label("Street").fill("Dlouhá 12");
  await label("Postal code").fill("110 00");
  await label("City").fill("Praha");
}

test("cash on delivery to a point from the map: a double click makes one order", async () => {
  await page.goto("/orders");
  await page.getByRole("link", { name: "New order" }).click();
  await expect(total()).toBeVisible();
  await addItem();
  await person(known);
  await page.getByRole("radio", { name: /výdejní místo/ }).check();
  await create().click();
  await expect(summary().getByRole("alert")).toHaveText("Still missing: pickup point, payment.");
  await page.getByRole("button", { name: "Choose a pickup point" }).focus();
  await page.keyboard.press("Enter");
  const map = page.frameLocator("iframe[title='Packeta pickup points']");
  await expect(map.getByRole("button", { name: /Z-BOX Praha 1/ })).toBeVisible();
  await expect(page.getByRole("button", { name: "Close", exact: true })).toBeFocused();
  await page.keyboard.press("Tab");
  await expect(map.getByRole("button", { name: /Z-BOX Praha 1/ })).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByText("Z-BOX Praha 1, Dlouhá, Dlouhá 1, 110 00 Praha")).toBeVisible();
  await expect(page.getByRole("button", { name: "Choose another point" })).toBeFocused();
  await page.keyboard.press("Enter");
  await map.getByRole("button", { name: /Z-BOX Brno/ }).click();
  await expect(
    page.getByText("Z-BOX Brno, Náměstí Svobody, Náměstí Svobody 5, 602 00 Brno"),
  ).toBeVisible();
  await expect(page.getByText("Z-BOX Praha 1, Dlouhá, Dlouhá 1, 110 00 Praha")).toHaveCount(0);
  await page.getByRole("radio", { name: /Dobírka/ }).check();
  await settled();
  await expectAccessible(page, "new order");
  const seen = await total().innerText();
  await create().dblclick();
  await expect(page.getByRole("heading", { name: /^Order \d+$/ })).toBeVisible();
  const main = page.getByRole("main");
  await expect(main).toContainText(`We emailed ${known} the order confirmation.`);
  await expect(main).toContainText("sent to the customer, not accepted by them");
  await expect(main).toContainText(seen);
  expect(placed(known)).toBe(1);
  const stored = await page.evaluate(() => JSON.stringify([localStorage, sessionStorage]));
  expect(stored).not.toContain(known);
});

const loadedAs = () =>
  page.evaluate(() => {
    const [entry] = performance.getEntriesByType("navigation") as PerformanceNavigationTiming[];
    return `${entry?.type} ${new URL(entry?.name ?? "").pathname}`;
  });

test("only this address may frame the map", async () => {
  const frames = async (path: string) =>
    /frame-src ([^;]*)/.exec(
      (await page.request.get(path)).headers()["content-security-policy"] ?? "",
    )?.[1];
  expect(await frames(PAGE)).toMatch(/^http:\/\/mocks\.localhost:\d+$/);
  const today = await frames("/");
  expect(today).not.toContain("mocks.");
  for (const path of ["/orders", "/orders/new/", `/orders/${crypto.randomUUID()}`])
    expect(await frames(path), path).toBe(today);
  await page.goto("/orders");
  await page.getByRole("link", { name: "New order" }).click();
  await expect(total()).toBeVisible();
  expect(await loadedAs()).toBe("navigate /orders/new");
  await page.getByRole("main").getByRole("link", { name: "Orders", exact: true }).click();
  await expect(page.getByRole("heading", { name: "Orders", level: 1 })).toBeVisible();
  expect(await loadedAs()).toBe("navigate /orders");
});

test("any other way in loads the page once more, and never twice", async () => {
  await page.goto("/orders/new/");
  await expect(total()).toBeVisible();
  await expect(page).toHaveURL(PAGE);
  expect(await loadedAs()).toBe("reload /orders/new");
  const own = await page.context().newPage();
  await own.addInitScript(() => {
    performance.getEntriesByType = () => [{ name: `${location.origin}/elsewhere` }] as never;
  });
  let documents = 0;
  own.on("request", (request) => {
    if (request.resourceType() === "document") documents += 1;
  });
  await start(own);
  await own.waitForTimeout(500);
  expect(documents).toBe(2);
  await own.close();
});

test("a map that does not load says what to do and keeps what was filled in", async () => {
  await start();
  await addItem();
  await person(`no-map-${run}@example.test`);
  await page.getByRole("radio", { name: /výdejní místo/ }).check();
  await settled();
  await page.route("**/v6/**", (route) => route.abort());
  await page.getByRole("button", { name: "Choose a pickup point" }).click();
  await expect(page.getByRole("dialog")).toContainText("Packeta cannot be reached");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(label("City")).toHaveValue("Praha");
  await expect(page.getByLabel(/^Quantity: /)).toHaveValue("1");
  await page.unroute("**/v6/**");
});

test("a known customer fills the page in, and what staff type meanwhile stays", async () => {
  await start();
  const order = /\/admin\/v1\/orders\/[0-9a-f-]{36}$/;
  const answers: (() => void)[] = [];
  await page.route(order, async (route) => {
    await new Promise<void>((resolve) => answers.push(resolve));
    await route.continue();
  });
  await page.getByRole("searchbox", { name: "Find a customer who already ordered" }).fill(known);
  await page.getByRole("button", { name: /Jana Nováková/ }).click();
  await typeAt(page, label("City"), "Brno");
  await expect(label("City")).toHaveValue("Brno");
  await expect.poll(() => answers.length).toBeGreaterThan(0);
  for (const answer of answers) answer();
  await expect(label("Email")).toHaveValue(known);
  await expect(label("Street")).toHaveValue("Dlouhá 12");
  await expect(label("City")).toHaveValue("Brno");
  await page.unroute(order);
});

async function holdDetails() {
  const url = /\/admin\/v1\/orders\/[0-9a-f-]{36}$/;
  let asked = false;
  let release = () => {};
  const released = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route(url, async (route) => {
    asked = true;
    await released;
    await route.continue();
  });
  return {
    asked: () => expect.poll(() => asked).toBe(true),
    release,
    done: () => page.unroute(url),
  };
}

const pickKnown = async () => {
  await page.getByRole("searchbox", { name: "Find a customer who already ordered" }).fill(known);
  await page.getByRole("button", { name: /Jana Nováková/ }).click();
};

async function readyFor(email: string) {
  await start();
  await addItem();
  await person(email);
  await page.getByRole("radio", { name: /PPL/ }).check();
  await page.getByRole("radio", { name: /převod/ }).check();
  await settled();
}

test("once another customer is picked, the order never goes to the one before", async () => {
  const before = `before-${run}@example.test`;
  const already = placed(known);
  await readyFor(before);
  const details = await holdDetails();
  await pickKnown();
  await details.asked();
  await expect(label("Email")).toHaveValue("");
  await create().click();
  await expect(summary().getByRole("alert")).toHaveText("Still missing: email, address.");
  details.release();
  await expect(label("Email")).toHaveValue(known);
  await create().click();
  await expect(page.getByRole("main")).toContainText(`We emailed ${known}`);
  await details.done();
  expect(placed(before)).toBe(0);
  expect(placed(known)).toBe(already + 1);
});

test("a customer whose details cannot be loaded leaves empty fields, not the one before", async () => {
  const before = `failed-${run}@example.test`;
  await readyFor(before);
  const details = /\/admin\/v1\/orders\/[0-9a-f-]{36}$/;
  await page.route(details, (route) => route.abort());
  await pickKnown();
  await expect(summary().getByRole("alert")).toContainText("could not be filled in");
  for (const field of ["Email", "Phone", "Name", "Street", "City"])
    await expect(label(field)).toHaveValue("");
  await create().click();
  await expect(summary().getByRole("alert")).toHaveText("Still missing: email, address.");
  expect(placed(before)).toBe(0);
  await page.unroute(details);
});

test("details that arrive after a change of the market are not filled in", async () => {
  await start();
  const details = await holdDetails();
  await pickKnown();
  await details.asked();
  await page.getByLabel("Market").first().selectOption({ label: "Slovensko (EUR)" });
  await expect(summary().getByRole("alert")).toContainText("could not be filled in");
  details.release();
  await page.waitForTimeout(500);
  await expect(label("Email")).toHaveValue("");
  await expect(label("City")).toHaveValue("");
  await details.done();
});

for (const [what, stays, gone, other, switched] of [
  [
    "shipping",
    /převod/,
    /PPL/,
    /na adresu/,
    (on: boolean) =>
      `UPDATE shipping_methods SET active = ${on} WHERE ${ofDemo} AND carrier = 'ppl'`,
  ],
  [
    "payment",
    /PPL/,
    /převod/,
    /Online platba/,
    (on: boolean) =>
      `UPDATE payment_methods SET enabled = ${on} WHERE ${ofDemo} AND kind = 'bank_transfer'
       AND market_id = (SELECT id FROM markets WHERE ${ofDemo} AND code = 'cz')`,
  ],
] as const)
  test(`a ${what} method that was taken away meanwhile is dropped after the refusal`, async () => {
    const email = `${what}-gone-${run}@example.test`;
    await start();
    await addItem();
    await person(email);
    for (const method of [stays, gone]) {
      await page.getByRole("radio", { name: method }).check();
      await settled();
    }
    sql(switched(false));
    try {
      await create().click();
      await expect(summary().getByRole("alert")).toContainText("no longer offered");
      await expect(page.getByRole("radio", { name: gone })).toHaveCount(0);
    } finally {
      sql(switched(true));
    }
    await page.getByRole("radio", { name: other }).check();
    await settled();
    await create().click();
    await expect(page.getByRole("heading", { name: /^Order \d+$/ })).toBeVisible();
    expect(placed(email)).toBe(1);
  });

test("a change of the delivery country drops the pickup point", async () => {
  await page.route("**/admin/v1/orders/preview", async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    const response = await route.fetch();
    const json = await response.json();
    if (json.checkout) json.checkout.ship_to_countries = ["CZ", "SK"];
    await route.fulfill({ response, json });
  });
  await start();
  await page.getByRole("radio", { name: /výdejní místo/ }).check();
  await page.getByRole("button", { name: "Choose a pickup point" }).click();
  await page
    .frameLocator("iframe")
    .getByRole("button", { name: /Z-BOX Praha 1/ })
    .click();
  await expect(page.getByText(/^Z-BOX Praha 1/)).toBeVisible();
  await label("Country").selectOption("SK");
  await expect(page.getByText("No pickup point chosen yet.")).toBeVisible();
  await expect(summary().getByRole("alert").first()).toContainText(
    "The country of delivery changed",
  );
  await page.unroute("**/admin/v1/orders/preview");
});

test("a wrong email and an incomplete company are refused by the server at their field", async () => {
  const refused = async (field: string, text: string) => {
    await label("Phone").focus();
    await expect(label(field)).toHaveAttribute("aria-invalid", "true");
    await expect(label(field)).toHaveAccessibleDescription(new RegExp(text));
  };
  const accepted = (field: string) => expect(label(field)).not.toHaveAttribute("aria-invalid");
  await start();
  await addItem();
  await person("jana@");
  await refused("Email", "Enter a valid email address.");
  await label("Email").fill(`company-${run}@example.test`);
  await label("Phone").focus();
  await accepted("Email");
  await page.getByText("Buying for a company").click();
  await refused("Company", "Enter the company name.");
  await label("Company").fill("Firma s.r.o.");
  await refused("Company ID (IČO)", "Enter a valid company ID.");
  await accepted("Company");
  await label("Company ID (IČO)").fill("123");
  await refused("Company ID (IČO)", "Enter a valid company ID.");
  await label("Company ID (IČO)").fill("27082440");
  await label("Phone").focus();
  await accepted("Company ID (IČO)");
  await expect(summary()).toContainText("VAT was charged because the company gave no VAT number.");
});

test("a sale without VAT shows the prices the customer pays, and no line for VAT", async () => {
  await start();
  await page.getByLabel("Market").first().selectOption({ label: "Slovensko (EUR)" });
  await expect(total()).toContainText("€");
  await addItem();
  const row = page.getByRole("listitem").filter({ hasText: SKU });
  const paid = summary().locator("dd").first();
  await expect(summary()).toContainText("Of which VAT");
  const withVat = await paid.innerText();
  await expect(row).toContainText(withVat);
  await person(`no-vat-${run}@example.test`);
  await label("Company").fill("Firma SK s.r.o.");
  await page.getByText("Buying for a company").click();
  await label("Company ID (IČO)").fill("36421928");
  await label("Tax ID (DIČ)").fill("2020123456");
  await label("VAT ID (IČ DPH)").fill("SK2020123451");
  await label("Phone").focus();
  await expect(summary()).toContainText("Total without VAT");
  await expect(summary()).not.toContainText("Of which VAT");
  await expect(paid).not.toHaveText(withVat);
  await expect(row).toContainText(await paid.innerText());
});

test("a new price is shown before anything is created, and a lost answer makes one order", async () => {
  const email = `lost-${run}@example.test`;
  const raise = (by: number) =>
    sql(`UPDATE price_intervals SET amount_minor = amount_minor + ${by} WHERE ${ofDemo}
         AND variant_id = (SELECT id FROM variants WHERE ${ofDemo} AND sku = '${SKU}')`);
  await start();
  await addItem();
  await person(email);
  await page.getByRole("radio", { name: /PPL/ }).check();
  await page.getByRole("radio", { name: /převod/ }).check();
  await settled();
  const before = await total().innerText();
  raise(1000);
  try {
    await create().click();
    await expect(summary().getByRole("alert")).toContainText(`The total changed from ${before} to`);
    await expect(total()).not.toHaveText(before);
    expect(placed(email)).toBe(0);
    const keys: (string | undefined)[] = [];
    await page.route("**/admin/v1/orders", async (route) => {
      if (route.request().method() !== "POST") return route.fallback();
      keys.push(route.request().headers()["idempotency-key"]);
      if (keys.length > 1) return route.fallback();
      await route.fetch();
      await route.abort();
    });
    await create().click();
    await expect(summary().getByRole("alert")).toContainText("the order may already exist");
    expect(placed(email)).toBe(1);
    await create().click();
    await expect(page.getByRole("main")).toContainText("QR code for the payment");
    expect(keys).toHaveLength(2);
    expect(keys[1]).toBe(keys[0]);
    expect(placed(email)).toBe(1);
  } finally {
    raise(-1000);
    await page.unroute("**/admin/v1/orders");
  }
});

test("stock that ran out meanwhile is named, and once it is back the order goes through", async () => {
  const email = `stock-${run}@example.test`;
  const variant = `(SELECT id FROM variants WHERE ${ofDemo} AND sku = '${SKU}')`;
  const [before, reserved] = sql(
    `SELECT on_hand, reserved FROM inventory_levels WHERE variant_id = ${variant}`,
  )
    .split("|")
    .map(Number) as [number, number];
  const stock = (onHand: number) =>
    sql(`UPDATE inventory_levels SET on_hand = ${onHand} WHERE variant_id = ${variant}`);
  await start();
  await addItem();
  await person(email);
  await page.getByLabel(/^Quantity: /).fill("3");
  await page.getByRole("radio", { name: /PPL/ }).check();
  await page.getByRole("radio", { name: /převod/ }).check();
  await settled();
  stock(reserved + 2);
  try {
    await create().click();
    await expect(page.getByText("Only 2 in stock.")).toBeVisible();
    await expect(summary().getByRole("alert")).toContainText("Check the items");
    expect(placed(email)).toBe(0);
  } finally {
    stock(before);
  }
  await create().click();
  await expect(summary().getByRole("alert")).toContainText("The total changed");
  await create().click();
  await expect(page.getByRole("heading", { name: /^Order \d+$/ })).toBeVisible();
  expect(placed(email)).toBe(1);
  await page.goBack();
  await expect(page).not.toHaveURL(PAGE);
});

test("the page fits a phone in every language", async () => {
  await page.setViewportSize({ width: 390, height: 844 });
  for (const [language, title] of [
    ["cs", "Nová objednávka"],
    ["sk", "Nová objednávka"],
    ["en", "New order"],
  ] as const) {
    await page.addInitScript((l) => localStorage.setItem("admin.locale", l), language);
    await start();
    await expect(page.getByRole("heading", { name: title, level: 1 })).toBeVisible();
    expect(await tooWide(page)).toEqual([]);
    await expectAccessible(page, `new order, ${language}`);
  }
  await page.setViewportSize({ width: 1280, height: 860 });
});

test("an answer that comes after a switch of shops does not open its order there", async ({
  browser,
}) => {
  const owner = `two-shops-${run}@example.test`;
  for (const name of ["One", "Two"])
    createTenant(`${name.toLowerCase()}-no-${run}`, `${name} ${run}`, owner);
  const own = await signInByMail(browser, owner);
  const market = sql(`SELECT id FROM markets WHERE ${ofDemo} AND code = 'cz'`);
  const preview = await adminApi<{ checkout: { missing: string[] } }>(
    page,
    "POST",
    "/orders/preview",
    { market_id: market, lines: [] },
  );
  preview.checkout.missing = [];
  const headers = { "access-control-allow-origin": "*" };
  await own.route("**/admin/v1/orders/preview", (route) =>
    route.request().method() === "POST"
      ? route.fulfill({ json: preview, headers })
      : route.continue(),
  );
  let answer: (() => void) | undefined;
  await own.route("**/admin/v1/orders", async (route) => {
    if (route.request().method() !== "POST") return route.continue();
    await new Promise<void>((resolve) => {
      answer = resolve;
    });
    await route
      .fulfill({ status: 201, json: { order_id: market, number: "1" }, headers })
      .catch(() => undefined);
  });
  await start(own);
  await create(own).click();
  await expect.poll(() => answer).toBeDefined();
  await expect(own.getByLabel("Phone", { exact: true })).toBeDisabled();
  await switchShop(own, "One", "Two");
  answer?.();
  await expect(own.getByRole("heading", { name: "Home", level: 1 })).toBeVisible();
  await own.waitForTimeout(500);
  await expect(own).toHaveURL(/\/$/);
  await own.context().close();
});
