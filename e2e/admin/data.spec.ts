/**
 * WP13b acceptance (admin): CSV imports of customers, historical orders, newsletter
 * subscribers and products (column mapping, dry-run report, apply), the order archive, the full data
 * export with its download, and a GDPR access + erasure request, on the seeded demo shop
 * (`make seed`). Every address is unique to the run and erased again at the end.
 */
import { readFileSync } from "node:fs";
import { expect, type Page, test } from "@playwright/test";
import { CZ, mail, newPage } from "../checkout/support";
import { rateHeaders } from "../rate-client";
import { expectAccessible, magicLink, openPage, run, sql, useEnglish } from "./support.ts";

test.describe.configure({ mode: "serial" });

async function signIn(page: Page, email: string): Promise<void> {
  await useEnglish(page);
  const since = new Date(Date.now() - 1000);
  await page.goto("/login");
  await page.getByLabel("Email").fill(email);
  await page.getByRole("button", { name: "Email me a sign-in link" }).click();
  await page.goto(await magicLink(email, since));
  await expect(page.getByRole("heading", { name: "Home" })).toBeVisible();
}

/** Uploads `csv` as `kind`, checks the dry run and applies it; returns the run page. */
async function importCsv(
  page: Page,
  kind: string,
  csv: string,
  mapping: Record<string, string> = {},
): Promise<void> {
  await openPage(page, "Settings", "Import", "CSV import");
  await expect(page.getByRole("heading", { name: "CSV import", level: 1 })).toBeVisible();
  await page.getByLabel("What to import").selectOption({ label: kind });
  await page.getByLabel("CSV file (at most 20 MB)").setInputFiles({
    name: `${run}.csv`,
    mimeType: "text/csv",
    buffer: Buffer.from(csv),
  });
  for (const [field, column] of Object.entries(mapping)) {
    await page.getByLabel(field, { exact: false }).first().selectOption(column);
  }
  await page.getByRole("button", { name: "Upload and check" }).click();
  await expect(page.getByRole("status").getByText("Checked", { exact: true })).toBeVisible({
    timeout: 30_000,
  });
}

async function apply(page: Page, result = "Imported"): Promise<void> {
  await page.getByRole("button", { name: /^Import \d+ / }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Import", exact: true }).click();
  await expect(page.getByRole("status").getByText(result, { exact: true })).toBeVisible({
    timeout: 30_000,
  });
}

test("a product file goes out, comes back with a new price, and then changes nothing", async ({
  page,
}) => {
  const sku = `CSV-${run}`.slice(0, 64);
  await signIn(page, "owner@lnen.example");
  await importCsv(page, "Products", `title,sku,price_cz,stock\nHrnek ${run},${sku},199,4\n`);
  await expect(page.getByText("The import creates 1 new product")).toBeVisible();
  await apply(page);

  await openPage(page, "Settings", "Import", "CSV import");
  await page.getByLabel("What to import").selectOption({ label: "Products" });
  await expectAccessible(page, "product import form");
  const [file] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("button", { name: "Download products" }).click(),
  ]);
  const lines = readFileSync(await file.path(), "utf8").split("\r\n");
  const row = lines.find((line) => line.includes(sku)) ?? "";
  expect(row).toContain(",199.00,");
  const edited = `${lines[0]}\r\n${row.replace(",199.00,", ",249.50,")}\r\n`;

  await importCsv(page, "Products", edited);
  const changes = page.getByRole("table", { name: "What will change" });
  await expect(changes.getByRole("row", { name: new RegExp(sku) })).toContainText("now CZK 249.50");
  await expectAccessible(page, "product import report");
  await apply(page);

  await importCsv(page, "Products", edited);
  await expect(page.getByText("There is nothing to change.")).toBeVisible();
  await expect(page.getByRole("button", { name: /^Import \d+ / })).toHaveCount(0);

  const wrong = Array.from({ length: 15 }, (_, n) => `Hrnek ${run},${sku}-${n},many`);
  await importCsv(page, "Products", `title,sku,price_cz\n${wrong.join("\n")}\n`);
  const mistakes = page.getByRole("table", { name: "Rows with errors" });
  await expect(mistakes.getByRole("row", { name: /^16 / })).toContainText("not a price");
  await expect(page.getByText("There is nothing to change.")).toHaveCount(0);
  await expectAccessible(page, "a long list of mistakes");
});

test("a WooCommerce export arrives with its variants for the market the merchant chose", async ({
  page,
}) => {
  const [mug, tee] = [`WOO-${run}`.slice(0, 60), `Tričko Woo ${run}`];
  const csv = [
    "ID,Type,SKU,Name,Published,In stock?,Stock,Regular price,Categories,Parent,Attribute 1 name,Attribute 1 value(s)",
    `1,simple,${mug},"Hrnek ""Woo"" ${run}",1,1,3,"9,50",,,,`,
    `2,variable,${mug}-T,${tee},1,1,,,,,Velikost,"S, M"`,
    `3,variation,${mug}-S,${tee} - S,1,1,4,"19,90",,${mug}-T,Velikost,S`,
    `4,variation,,${tee},1,1,,"19,90",,${mug}-T,Velikost,`,
    `5,grouped,,Sada ${run},1,1,,,,,,`,
  ].join("\n");
  await signIn(page, "owner@lnen.example");
  const market = page.getByLabel("Market of the prices in the file");
  const choose = async () => {
    await openPage(page, "Settings", "Import", "CSV import");
    await page.getByLabel("What to import").selectOption({ label: "Products" });
    await expect(market).toHaveCount(0);
    await page.getByLabel("CSV file (at most 20 MB)").setInputFiles({
      name: "wc-product-export.csv",
      mimeType: "text/csv",
      buffer: Buffer.from(csv),
    });
    await market.selectOption({ label: "Slovensko" });
  };
  await choose();
  await expectAccessible(page, "WooCommerce import form");
  await page.getByRole("button", { name: "Upload and check" }).click();
  await expect(page.getByText("Its prices belong to the market Slovensko")).toContainText("EUR");
  await expect(page.getByText("The import creates 2 new products")).toBeVisible();
  const mistakes = page.getByRole("table", { name: "Rows with errors" });
  await expect(mistakes.getByRole("row", { name: /^5 / })).toContainText("for any value");
  await expect(mistakes.getByRole("row", { name: /^6 / })).toContainText("Only simple products");
  await expectAccessible(page, "WooCommerce import report");
  await apply(page, "Imported, 2 rows with errors");

  await choose();
  await page.getByRole("button", { name: "Upload and check" }).click();
  await expect(page.getByRole("status").getByText("Checked", { exact: true })).toBeVisible({
    timeout: 30_000,
  });
  await expect(page.getByRole("button", { name: /^Import \d+ / })).toHaveCount(0);
});

test("the sample files pass the check as they are", async ({ page }) => {
  await signIn(page, "owner@lnen.example");
  for (const kind of ["Customers", "Old orders", "Newsletter subscribers"]) {
    await openPage(page, "Settings", "Import", "CSV import");
    await page.getByLabel("What to import").selectOption({ label: kind });
    const [sample] = await Promise.all([
      page.waitForEvent("download"),
      page.getByRole("button", { name: "Download a sample file" }).click(),
    ]);
    await page.getByLabel("CSV file (at most 20 MB)").setInputFiles(await sample.path());
    await page.getByRole("button", { name: "Upload and check" }).click();
    await expect(page.getByRole("button", { name: /^Import 1 / })).toBeVisible({ timeout: 30_000 });
    await expect(page.getByRole("table", { name: "Rows with errors" })).toHaveCount(0);
  }
});

test("merchant imports, exports and answers a GDPR request", async ({ page }) => {
  // CI run 36220248489: 62.7 s of progressing UI work, including five axe scans,
  // six import polls (14.6 s) and export readiness (3.7 s). Budget this complete
  // workflow at 2x measured latency; individual operation deadlines stay bounded.
  test.setTimeout(120_000);
  const anna = `anna-${run}@example.com`;
  const news = `news-${run}@example.com`;
  const cold = `cold-${run}@example.com`;
  await signIn(page, "owner@lnen.example");

  // Customers: a semicolon file with Czech headers, one bad row reported by line.
  await importCsv(
    page,
    "Customers",
    `E-mail;Jméno;street;city;postal_code;country\n${anna};Anna Nová;Dlouhá 1;Praha;11000;CZ\nnot-an-email;X;;;;\n`,
    { "Email *": "E-mail", Name: "Jméno" },
  );
  const errors = page.getByRole("table", { name: "Rows with errors" });
  await expect(errors.getByRole("row", { name: /3 .*not-an-email/ })).toBeVisible();
  await expectAccessible(page, "import report");
  await apply(page, "Imported, 1 row with errors");
  await expect(errors, "what was left out stays open").toBeVisible();

  // The imported account is listed and found by name under Customers.
  await openPage(page, "Customers");
  await expect(page.getByRole("heading", { name: "Customers", level: 1 })).toBeVisible();
  await page.getByLabel("Search by name or email").fill("Anna Nová");
  await expect(page.getByRole("row", { name: new RegExp(anna) })).toBeVisible();
  await page.getByLabel("Search by name or email").fill(anna);
  await expect(page.getByRole("status").getByText("1 customer")).toBeVisible();
  await expectAccessible(page, "customers");

  // Historical orders land in the archive, nowhere else.
  await importCsv(
    page,
    "Old orders",
    `order_number,placed_at,email,currency,total,status,item_name,quantity,unit_price\nOLD-${run},2023-02-01,${anna},CZK,249.00,Vyřízeno,Tričko,1,249.00\n`,
  );
  await apply(page);
  await openPage(page, "Orders", "Order archive");
  await page.getByLabel("Order number, email or name").fill(`OLD-${run}`);
  const archived = page.getByRole("row", { name: new RegExp(`OLD-${run}.*Completed`) });
  await expect(archived).toBeVisible();
  await archived.getByText("Show items (1)").click();
  await expect(
    archived.getByText("Original status: Vyřízeno").filter({ visible: true }),
  ).toHaveCount(1);
  await expectAccessible(page, "order archive");

  // Subscribers: only the row with consent evidence becomes marketable.
  await importCsv(
    page,
    "Newsletter subscribers",
    `email,consent_at,consent_source\n${news},2023-05-01T08:00:00Z,old shop checkout\n${cold},,\n`,
  );
  await apply(page);
  const outcome = page.getByRole("status").filter({ hasText: /\d+ of \d+ done/ });
  await expect(outcome.getByText("Subscribed (with consent)")).toBeVisible();
  await expect(outcome.getByText(/^Waiting: they get newsletters after/)).toBeVisible();

  // Full export: prepared in the background, then downloaded through a short-lived link.
  await openPage(page, "Settings", "Team and security", "Export and privacy");
  await expect(page.getByRole("heading", { name: "Export and privacy", level: 1 })).toBeVisible();
  await expectAccessible(page, "export and privacy");
  const creation = page.waitForResponse(
    (response) =>
      response.url().endsWith("/admin/v1/data-exports") && response.request().method() === "POST",
  );
  await page.getByRole("button", { name: "Prepare export" }).click();
  const created = await creation;
  expect(created.status()).toBe(202);
  const { id: exportId } = (await created.json()) as { id: string };
  const sent = created.request().headers();
  // Old exports remain on repeated runs. Wait for this job, not any "Ready" row.
  await expect
    .poll(
      async () => {
        const response = await page.request.get(`${created.url()}/${exportId}`, {
          headers: {
            authorization: sent.authorization ?? "",
            "x-tenant-id": sent["x-tenant-id"] ?? "",
          },
        });
        expect(response.ok()).toBe(true);
        return ((await response.json()) as { status: string }).status;
      },
      { timeout: 60_000 },
    )
    .toBe("ready");
  await page.reload();
  const exports = page.getByRole("table", { name: "Export all shop data" });
  const newest = exports.getByRole("row").nth(1);
  await expect(newest.getByText("Ready", { exact: true })).toBeVisible();
  const zip = page.waitForEvent("download");
  const requested = page.waitForRequest(
    (request) =>
      request.url().endsWith(`/data-exports/${exportId}/download`) && request.method() === "POST",
  );
  await newest.getByRole("button", { name: "Download" }).click();
  await requested;
  expect((await zip).suggestedFilename()).toMatch(/\.zip$/);

  // GDPR: the person's data as JSON, then erasure with a typed confirmation.
  await openPage(page, "Settings", "Team and security", "Export and privacy");
  await page.getByLabel("Person's email").fill(anna);
  const json = page.waitForEvent("download");
  await page.getByRole("button", { name: "Download their data" }).click();
  const doc = JSON.parse(readFileSync(await (await json).path(), "utf8")) as {
    customer: { name: string };
    archived_orders: { number: string }[];
  };
  expect(doc.customer.name).toBe("Anna Nová");
  expect(doc.archived_orders[0]?.number).toBe(`OLD-${run}`);

  await page.getByRole("button", { name: "Erase their data" }).click();
  const dialog = page.getByRole("dialog", { name: "Erase personal data?" });
  const erase = dialog.getByRole("button", { name: "Erase their data" });
  await expect(erase).toBeDisabled();
  await dialog.getByLabel("Email again").fill(anna);
  await expectAccessible(page, "erasure dialog");
  await erase.click();
  await expect(page.getByText(/^Erased: 1 orders anonymized, 0 invoices kept\.$/)).toBeVisible();

  // Nothing of Anna is left in the archive; the subscribers of this run are erased too.
  await openPage(page, "Orders", "Order archive");
  await page.getByLabel("Order number, email or name").fill(`OLD-${run}`);
  const erasedRow = page.getByRole("row", { name: new RegExp(`OLD-${run}`) });
  await expect(erasedRow).toContainText("Customer details removed");
  await expect(erasedRow).not.toContainText(anna);
  expect(sql(`SELECT email FROM archived_orders WHERE number = 'OLD-${run}'`)).toBe(
    "erased@erased.invalid",
  );
  for (const email of [news, cold]) {
    await openPage(page, "Settings", "Team and security", "Export and privacy");
    await page.getByLabel("Person's email").fill(email);
    await page.getByRole("button", { name: "Erase their data" }).click();
    await page.getByRole("dialog").getByLabel("Email again").fill(email);
    const erased = page.waitForResponse(
      (response) =>
        response.url().endsWith("/admin/v1/privacy/erasure") &&
        response.request().method() === "POST",
    );
    await page.getByRole("dialog").getByRole("button", { name: "Erase their data" }).click();
    expect((await erased).status()).toBe(200);
    await expect(page.getByRole("dialog")).toBeHidden();
    await expect(page.getByText(/^Erased:/).first()).toBeVisible();
  }
});

test("GDPR access and erasure include an M2 product watch", async ({ page, browser }) => {
  const email = `privacy-watch-${run}@example.test`;
  const variant = sql(`SELECT v.id FROM variants v JOIN product_translations t
    ON t.product_id=v.product_id WHERE t.slug='cepice-s-bambuli' AND t.locale='cs'
    ORDER BY v.position LIMIT 1`);
  const shopper = await newPage(browser);
  try {
    const watch = await shopper.request.post(`${CZ}/_p/watch`, {
      headers: { origin: CZ, ...rateHeaders(shopper) },
      data: { variant_id: variant, kind: "back_in_stock", email },
    });
    expect(watch.status()).toBe(202);
    const confirmation = await mail(email, "Potvrďte upozornění na produkt");
    const link = confirmation.Text.match(
      /https?:\/\/[^\s]+\/watch\/confirm\?token=[0-9a-f]{64}/,
    )?.[0];
    if (!link) throw new Error("watch confirmation link missing");
    await shopper.goto(link);
    await shopper.getByRole("button", { name: "Potvrdit" }).click();
    await expect(shopper.getByRole("status")).toContainText("potvrzené");

    await signIn(page, "owner@lnen.example");
    await openPage(page, "Settings", "Team and security", "Export and privacy");
    await page.getByLabel("Person's email").fill(email);
    const download = page.waitForEvent("download");
    await page.getByRole("button", { name: "Download their data" }).click();
    const doc = JSON.parse(readFileSync(await (await download).path(), "utf8")) as {
      flow_watches: { email: string; kind: string; status: string }[];
    };
    expect(doc.flow_watches).toEqual([
      expect.objectContaining({ email, kind: "back_in_stock", status: "confirmed" }),
    ]);

    await page.getByRole("button", { name: "Erase their data" }).click();
    const dialog = page.getByRole("dialog", { name: "Erase personal data?" });
    await dialog.getByLabel("Email again").fill(email);
    const response = page.waitForResponse(
      (r) => r.url().endsWith("/admin/v1/privacy/erasure") && r.request().method() === "POST",
    );
    await dialog.getByRole("button", { name: "Erase their data" }).click();
    expect((await response).status()).toBe(200);
    await expect(dialog).toBeHidden();
    expect(sql(`SELECT count(*) FROM flow_watches WHERE email='${email}'`)).toBe("0");
    await page.getByLabel("Person's email").fill(email);
    const after = page.waitForEvent("download");
    await page.getByRole("button", { name: "Download their data" }).click();
    const erased = JSON.parse(readFileSync(await (await after).path(), "utf8")) as {
      flow_watches: unknown[];
    };
    expect(erased.flow_watches).toEqual([]);
  } finally {
    await shopper.context().close();
  }
});
