import { describe, expect, it } from "vitest";
import type { DraftLine } from "./new-order.ts";
import { byProduct, itemChanges, someChange } from "./order-items.ts";

const lines = [
  { id: "shirt", quantity: 2 },
  { id: "hoodie", quantity: 1 },
];
const added = (variant_id: string, quantity: string): DraftLine => ({
  variant_id,
  quantity,
  name: variant_id,
  variant: "",
  sku: variant_id,
  image: null,
});

describe("itemChanges", () => {
  it("names only the lines staff changed, so a change by somebody else stays", () => {
    expect(itemChanges(lines, { typed: { shirt: "1" }, added: [] })).toEqual({
      lines: [{ order_line_id: "shirt", quantity: 1 }],
      add: [],
    });
  });

  it("removes a line with 0 and adds products with their variant", () => {
    expect(itemChanges(lines, { typed: { hoodie: "0" }, added: [added("cap", " 3 ")] })).toEqual({
      lines: [{ order_line_id: "hoodie", quantity: 0 }],
      add: [{ variant_id: "cap", quantity: 3 }],
    });
  });

  it("is no change when a line has the typed quantity already or left the order", () => {
    const same = itemChanges(lines, { typed: { shirt: "2", gone: "5" }, added: [] });
    expect(same).toEqual({ lines: [], add: [] });
    expect(someChange(same)).toBe(false);
  });

  it.each(["", "-1", "1.5", "1000", "two"])("cannot be asked for with the quantity %j", (q) => {
    expect(itemChanges(lines, { typed: { shirt: q }, added: [] })).toBeUndefined();
    expect(itemChanges(lines, { typed: {}, added: [added("cap", q)] })).toBeUndefined();
  });

  it("does not add a product with 0 pieces", () => {
    expect(itemChanges(lines, { typed: {}, added: [added("cap", "0")] })).toBeUndefined();
  });
});

describe("byProduct", () => {
  it("asks for one product at a time, with every row that changes it", () => {
    const order = [
      { id: "cap-1", quantity: 1, variant_id: "cap" },
      { id: "hoodie", quantity: 1, variant_id: null },
    ];
    const changes = itemChanges(order, {
      typed: { "cap-1": "3", hoodie: "0" },
      added: [added("cap", "2"), added("scarf", "1")],
    });
    expect(byProduct(order, changes)).toEqual([
      {
        rows: ["cap-1", "cap"],
        changes: {
          lines: [{ order_line_id: "cap-1", quantity: 3 }],
          add: [{ variant_id: "cap", quantity: 2 }],
        },
      },
      {
        rows: ["hoodie"],
        changes: { lines: [{ order_line_id: "hoodie", quantity: 0 }], add: [] },
      },
      { rows: ["scarf"], changes: { lines: [], add: [{ variant_id: "scarf", quantity: 1 }] } },
    ]);
  });
});
