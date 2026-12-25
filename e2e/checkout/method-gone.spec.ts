import { expect, type Page, test } from "@playwright/test";
import { CZ, fillContactAndAddress, newPage, toCheckout } from "./support";

/** The shop stopped offering `carrier` after this page was opened. */
async function stopOffering(page: Page, carrier: string) {
  await page.route("**/_p/checkout/shipping", (route) =>
    route.fulfill({
      status: 422,
      contentType: "application/problem+json",
      json: { type: "about:blank", title: "", status: 422, code: "unknown_shipping_method" },
    }),
  );
  await page.route("**/_p/checkout", async (route) => {
    const answer = await route.fetch();
    const view = await answer.json();
    view.shipping_methods = view.shipping_methods.filter(
      (m: { carrier: string }) => m.carrier !== carrier,
    );
    await route.fulfill({ response: answer, json: view });
  });
}

for (const { carrier, name } of [
  { carrier: "ppl", name: /PPL – kurýr/ },
  { carrier: "packeta_pickup", name: /Zásilkovna – výdejní místo/ },
])
  test(`an open checkout drops ${carrier} once the shop refuses it`, async ({ browser }) => {
    const page = await newPage(browser);
    await toCheckout(page, CZ, "tricko-henley");
    await fillContactAndAddress(page, null);
    await stopOffering(page, carrier);
    const gone = page.getByRole("radio", { name });
    await gone.check({ force: true });
    if (carrier === "packeta_pickup")
      await page
        .frameLocator('iframe[title="Packeta"]')
        .getByRole("button", { name: /Z-BOX/ })
        .first()
        .dispatchEvent("click");
    await expect(page.getByRole("alert")).toContainText("vyberte dopravu a platbu");
    await expect(gone).toHaveCount(0);
    await expect(page.getByText("Vyberte výdejní místo.")).toHaveCount(0);
    await page.context().close();
  });
