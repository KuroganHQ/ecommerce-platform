import { expect, test, vi } from "vitest";
import {
  levelFilter,
  productFilter,
  productParams,
  productView,
  productViewParams,
} from "./product-filter.ts";
import { todoRows } from "./todo.ts";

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

const shown = (address: string) => {
  const params: Record<string, string[]> = {};
  for (const [key, value] of new URL(address, "http://admin.localhost").searchParams)
    params[key] = [...(params[key] ?? []), value];
  return productView(productFilter(params));
};

test("Home opens the products that run low as their own view", () => {
  const access = { role: "staff", superadmin: false } as const;
  const todo = {
    orders_to_ship: 0,
    payment_exceptions: 0,
    withdrawals: 0,
    products_to_restock: 4,
    reviews: 0,
    first_steps: [],
  };
  expect(todoRows(todo, access).map((row) => shown(row.href))).toEqual(["low"]);
});

test("a view stays open with more filters and closes when one of its own changes", () => {
  const low = "/products?status=active&stock=low&allow_backorder=false";
  expect(shown("/products")).toBe("all");
  expect(shown(`${low}&brand=Lipa&q=tee`)).toBe("low");
  expect(shown("/products?status=active&stock=out&allow_backorder=false")).toBe("out");
  expect(shown("/products?stock=low")).toBe("all");
  expect(shown(`${low}&stock=out`)).toBe("all");
  expect(shown(`${low}&status=draft`)).toBe("all");
});

test("choosing a view sets its filters and takes off those of the last one", () => {
  expect(productViewParams("low")).toEqual({
    status: ["active"],
    stock: ["low"],
    allow_backorder: false,
  });
  expect(productViewParams("out")).toEqual({
    status: ["active"],
    stock: ["out"],
    allow_backorder: false,
  });
  expect(productViewParams("all")).toEqual({
    status: undefined,
    stock: undefined,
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
