import { expect, test, vi } from "vitest";
import { levelFilter, productFilter, productParams } from "./product-filter.ts";

vi.hoisted(() =>
  Object.assign(globalThis, {
    document: { documentElement: {} },
    localStorage: { getItem: (key: string) => (key === "admin.locale" ? "en" : null) },
  }),
);

const id = "0197a8b2-07b4-7f34-b76f-2d5c31300549";
const other = "0197a8b2-07b4-7f34-b76f-2d5c31300550";

test("the address of the products page carries every filter", () => {
  const filter = productFilter({
    q: "tee",
    status: ["active", "lost", "draft", "active"],
    category: [id, "tees", other],
    brand: ["Žabka & syn", "", "Basic"],
    stock: ["low", "gone"],
    allow_backorder: "false",
    missing_picture: "true",
    market_id: id,
    price_min: "100",
    price_max: "250050",
  });
  expect(filter).toEqual({
    q: "tee",
    status: ["active", "draft"],
    category_id: [id, other],
    brand: ["Žabka & syn", "Basic"],
    stock: ["low"],
    allow_backorder: false,
    missing_picture: true,
    market_id: id,
    price_min: 100,
    price_max: 250050,
  });
  expect(productParams(filter)).toEqual({
    q: "tee",
    status: ["active", "draft"],
    category: [id, other],
    brand: ["Žabka & syn", "Basic"],
    stock: ["low"],
    allow_backorder: false,
    missing_picture: true,
    market_id: id,
    price_min: 100,
    price_max: 250050,
  });
});

test("an old link with one status and one category still works", () => {
  expect(productFilter({ status: "active", category: id })).toEqual({
    status: ["active"],
    category_id: [id],
  });
});

test("what the server would refuse is ignored", () => {
  expect(
    productFilter({
      q: "",
      status: "sold",
      category: "tees",
      stock: "gone",
      allow_backorder: "maybe",
      missing_picture: "false",
      price_min: "100",
    }),
  ).toEqual({});
  expect(productFilter({ market_id: id, price_min: "1.5", price_max: "-3" })).toEqual({});
});

test("a filter that is taken off leaves the address", () => {
  expect(productParams({ category_id: undefined, allow_backorder: undefined })).toEqual({
    category: undefined,
    allow_backorder: undefined,
  });
});

test("the address of the stock page carries its filters, old links included", () => {
  expect(levelFilter({ product: id, q: "tee", state: "out" })).toEqual({
    product_id: id,
    q: "tee",
    state: ["out"],
  });
  expect(levelFilter({ state: ["low", "enough", "all"], allow_backorder: "true" })).toEqual({
    state: ["low", "enough"],
    allow_backorder: true,
  });
  expect(levelFilter({})).toEqual({});
});
