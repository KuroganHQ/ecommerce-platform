import { expect, type Page, test } from "@playwright/test";
import { CZ, fillContactAndAddress, newPage, toCheckout } from "./support";

const PPL = /PPL – kurýr/;

async function openCheckout(page: Page) {
  await toCheckout(page, CZ, "tricko-henley");
  await fillContactAndAddress(page, null);
}

/** The shop stopped offering `carrier` after this page was opened: `step` is refused. */
async function stopOffering(
  page: Page,
  carrier: string,
  step: "shipping" | "payment" = "shipping",
  reload: Promise<void> = Promise.resolve(),
) {
  await page.route(`**/_p/checkout/${step}`, (route) =>
    route.fulfill({
      status: 422,
      contentType: "application/problem+json",
      json: {
        type: "about:blank",
        title: "",
        status: 422,
        code: step === "payment" ? "cod_not_allowed" : "unknown_shipping_method",
      },
    }),
  );
  await page.route("**/_p/checkout", async (route) => {
    const answer = await route.fetch();
    const view = await answer.json();
    const gone = view.shipping_methods.find((m: { carrier: string }) => m.carrier === carrier);
    view.shipping_methods = view.shipping_methods.filter((m: unknown) => m !== gone);
    if (view.shipping_method_id === gone.id) view.shipping_method_id = null;
    await reload;
    await route.fulfill({ response: answer, json: view });
  });
}

async function expectGone(page: Page, method: RegExp) {
  await expect(page.getByRole("alert")).toContainText("vyberte dopravu a platbu");
  await expect(page.getByRole("radio", { name: method })).toHaveCount(0);
}

test("an open checkout drops a courier once the shop refuses it", async ({ browser }) => {
  const page = await newPage(browser);
  await openCheckout(page);
  await stopOffering(page, "ppl");
  await page.getByRole("radio", { name: PPL }).click();
  await expectGone(page, PPL);
  await page.context().close();
});

test("an open checkout drops a pickup method with its waiting choice", async ({ browser }) => {
  const pickup = /Zásilkovna – výdejní místo/;
  const page = await newPage(browser);
  await openCheckout(page);
  await stopOffering(page, "packeta_pickup");
  await page.getByRole("radio", { name: pickup }).click();
  await page
    .frameLocator('iframe[title="Packeta"]')
    .getByRole("button", { name: /Z-BOX/ })
    .first()
    .dispatchEvent("click");
  await expectGone(page, pickup);
  await expect(page.getByText("Vyberte výdejní místo.")).toHaveCount(0);
  await page.context().close();
});

test("refused cash on delivery drops the courier that is gone", async ({ browser }) => {
  const page = await newPage(browser);
  await openCheckout(page);
  const cod = page.getByRole("radio", { name: /Dobírka/ });
  await page.getByRole("radio", { name: PPL }).click();
  await expect(cod).toBeEnabled();
  await stopOffering(page, "ppl", "payment");
  await cod.click();
  await expectGone(page, PPL);
  await page.context().close();
});

test("nothing can be chosen until the offer is loaded again", async ({ browser }) => {
  const page = await newPage(browser);
  await openCheckout(page);
  let finish!: () => void;
  const reload = new Promise<void>((resolve) => {
    finish = resolve;
  });
  await stopOffering(page, "ppl", "shipping", reload);
  await page.getByRole("radio", { name: PPL }).click();
  await expect(page.getByRole("alert")).toContainText("vyberte dopravu a platbu");
  const home = page.getByRole("radio", { name: /Zásilkovna – na adresu/ });
  await expect(home).toBeDisabled();
  finish();
  await expectGone(page, PPL);
  await expect(home).toBeEnabled();
  await page.context().close();
});
