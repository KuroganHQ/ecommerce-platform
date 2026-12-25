import type { OrderPayment } from "@platform/storefront-sdk/types";
import { experimental_AstroContainer as AstroContainer } from "astro/container";
import { expect, test } from "vitest";
import OrderChange from "./OrderChange.astro";

const money = (formatted: string) => ({ amount_minor: 1, currency: "CZK", formatted });
const change = {
  id: "c",
  expires_at: "2026-12-24T09:30:00Z",
  difference: money("50 Kč"),
  new_total: money("750 Kč"),
  added: [{ sku: "CAP", name: "Čepice", options_label: "", quantity: 1, total: money("150 Kč") }],
  removed: [],
} as unknown as NonNullable<OrderPayment["change"]>;
const m = { "order.change_note": "Zaplaťte {amount} do {date}", "order.change_total": "Celkem" };

async function shown(checking_until: string | null) {
  const container = await AstroContainer.create();
  const props = { m, due: "24. 12. 2026", payment: { change, checking_until } };
  return container.renderToString(OrderChange, { props });
}

test("a waiting change asks for the difference only while it can be paid", async () => {
  expect(await shown(null)).toContain("Zaplaťte 50 Kč do 24. 12. 2026");
  const checking = await shown("2026-12-25T09:30:00Z");
  expect(checking).not.toContain("Zaplaťte");
  expect(checking).toContain("Čepice");
  expect(checking).toContain("750 Kč");
});
