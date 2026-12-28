import { expect, it, vi } from "vitest";
import { orderFilter } from "./order-filter.ts";
import { viewParams, viewQuery } from "./saved-views.ts";

vi.mock("../i18n/index.ts", () => ({ t: (key: string) => key }));

it("keeps what the filters say, but never the search text", () => {
  const filter = orderFilter({
    q: "jana@example.test",
    to_ship: "true",
    status: ["processing", "confirmed"],
    placed_from: "2026-12-01",
  });
  expect(viewQuery(filter)).toBe(
    "placed_from=2026-12-01&status=confirmed&status=processing&to_ship=true",
  );
  expect(viewQuery(orderFilter({ q: "jana" }))).toBe("");
});

it("is the same view whatever the order of the filters in the address", () => {
  const stored = "status=processing&status=confirmed&payment_method=cod";
  const read = viewQuery(orderFilter(viewParams(stored)));
  expect(read).toBe("payment_method=cod&status=confirmed&status=processing");
  expect(viewQuery(orderFilter(viewParams(read)))).toBe(read);
});

it("reads back every kind of filter", () => {
  const stored =
    "currency=CZK&payment_method=cod&placed_from=2026-12-01&to_ship=true&total_min=100000";
  expect(viewQuery(orderFilter(viewParams(stored)))).toBe(stored);
});

it("leaves out what the list no longer knows", () => {
  expect(viewQuery(orderFilter(viewParams("status=lost&payment_method=cod")))).toBe(
    "payment_method=cod",
  );
});
