import { expect, test } from "@playwright/test";
import {
  acceptAndPlace,
  CZ,
  chooseCashOnDelivery,
  fillContactAndAddress,
  newPage,
  receiptNumber,
  toCheckout,
} from "./support";

test("a questionnaire switched on after the button was pressed is not answered for the buyer", async ({
  browser,
}) => {
  const page = await newPage(browser);
  await toCheckout(page, CZ, "tricko-henley");
  await fillContactAndAddress(page, "heureka-open@example.test");
  await chooseCashOnDelivery(page);
  await page.route(/\/_p\/checkout\/(contact|addresses)$/, async (route) => {
    const answer = await route.fetch();
    await route.fulfill({ response: answer, json: { ...(await answer.json()), heureka: "cz" } });
  });
  const [placed] = await Promise.all([
    page.waitForRequest((r) => new URL(r.url()).pathname === "/_p/checkout/place-order"),
    acceptAndPlace(page),
  ]);
  expect(placed.postDataJSON()).toMatchObject({ heureka_refused: null });
  await receiptNumber(page);
  await page.context().close();
});
