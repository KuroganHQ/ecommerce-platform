import { expect, it } from "vitest";
import { onEvent, shops } from "./server.mjs";

it("forgets a shop only for the installation it knows", async () => {
  const shop = { name: "Lnen & Co.", key: "ecp_new", installation: "second" };
  shops.set("shop", shop);
  const bye = { type: "app.uninstalled", shop_id: "shop", data: {} };
  await onEvent({ ...bye, installation_id: "first" });
  expect(shops.get("shop")).toBe(shop);
  await onEvent({ ...bye, installation_id: "second" });
  expect(shops.has("shop")).toBe(false);
});
