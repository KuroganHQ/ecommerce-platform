import { type Browser, expect, type Page, test } from "@playwright/test";
import { testRateHeaders } from "../rate-client";
import { addLine, checkoutOf, checkoutReady, FRESH_SK, newPage, SK, submitStart } from "./support";

const OWN = "tricko-basic";
const CHOSEN = "tricko-oversize";

async function assistantLink(shop: string): Promise<{ url: string; name: string }> {
  const use = async (name: string, args: Record<string, unknown>) => {
    const res = await fetch(`${shop}/cs/_p/mcp`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        accept: "application/json, text/event-stream",
        ...testRateHeaders(),
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name, arguments: args },
      }),
    });
    const line = (await res.text()).split("\n").find((l) => l.includes('"result"')) ?? "";
    const { result } = JSON.parse(line.replace(/^data: /, ""));
    expect(result.isError, `${name}: ${line}`).toBeFalsy();
    return JSON.parse(result.content[0].text);
  };
  const product = await use("get_product", { slug: CHOSEN });
  const chosen = product.variants.find((v: { stock: string }) => v.stock !== "out_of_stock");
  const cart = await use("update_cart", {
    items: [{ variant_id: chosen.variant_id, quantity: 2 }],
  });
  const { url } = await use("create_checkout_link", { cart_id: cart.cart_id });
  return { url, name: product.name };
}

async function openedWith(browser: Browser, shop: string) {
  const link = await assistantLink(shop);
  const page = await newPage(browser);
  await page.goto(`${shop}/cs/`);
  await addLine(page, shop, OWN);
  return { page, ...link };
}

async function readsAsTheAssistants(page: Page, name: string, replaces: string) {
  await expect(page.getByRole("heading", { name: "Košík od vašeho AI asistenta" })).toBeVisible();
  expect(await page.locator("html").getAttribute("lang")).toBe("cs");
  await expect(page.getByRole("listitem")).toContainText(`2× ${name}`);
  await expect(page.getByText(replaces)).toBeVisible();
  await expect(page.getByText("kde jste skončili")).toHaveCount(0);
}

async function confirmed(page: Page, checkout: string, name: string) {
  await page.getByRole("button", { name: "Pokračovat k pokladně" }).click();
  await page.waitForURL(checkout);
  await checkoutReady(page);
  expect(await page.locator("html").getAttribute("lang")).toBe("cs");
  await expect(page.getByText(`2× ${name}`).first()).toBeAttached();
}

const ownCart = async (page: Page, shop: string) =>
  (await (await page.request.get(`${shop}/_p/cart`)).json()).lines.map(
    (l: { slug: string }) => l.slug,
  );

test("an assistant's cart says what it is and takes the own one's place only when confirmed", async ({
  browser,
}) => {
  const { page, url, name } = await openedWith(browser, FRESH_SK);
  await page.goto(url);
  await readsAsTheAssistants(page, name, "Máte-li v tomto prohlížeči už svůj košík, nahradí ho");
  expect(await ownCart(page, FRESH_SK), "looking takes nothing").toEqual([OWN]);
  await confirmed(page, `${FRESH_SK}/checkout`, name);
  expect(await ownCart(page, FRESH_SK)).toEqual([CHOSEN]);
  await page.context().close();
});

test("on the separate checkout address it replaces the purchase in progress there", async ({
  browser,
}) => {
  const { page, url, name } = await openedWith(browser, SK);
  const checkout = `${checkoutOf(SK)}/`;
  await Promise.all([page.waitForURL(checkout), submitStart(page)]);
  await page.goto(`${SK}/cs/`);
  await addLine(page, SK, OWN);
  await page.goto(url);
  await readsAsTheAssistants(page, name, "Máte-li už v pokladně rozpracovaný nákup, nahradí ho");
  await confirmed(page, checkout, name);
  expect(await ownCart(page, SK), "the cart in the shop stays").toEqual([OWN]);
  await page.goto(url);
  await expect(page.getByRole("heading", { name: "Košík od vašeho AI asistenta" })).toBeVisible();
  await expect(page.getByRole("alert")).toContainText("Odkaz už neplatí");
  await page.context().close();
});
