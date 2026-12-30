/**
 * A body for every request of the reference that takes one. Words in capitals, such as PRODUCT_ID,
 * stand for ids of the reader's shop. test/reference.test.ts holds them to openapi.json.
 */
const category = { translations: [{ locale: "cs", name: "Trička", slug: "tricka" }] };
const collection = { kind: "manual", name: "Summer picks", product_ids: ["PRODUCT_ID"] };
const coupon = { code: "SUMMER10", discount: { type: "percent", basis_points: 1000 } };
const page = {
  kind: "page",
  status: "draft",
  translations: [
    {
      locale: "cs",
      title: "O nás",
      slug: "o-nas",
      blocks: [{ type: "rich_text", html: "<p>Šijeme v Brně.</p>" }],
    },
  ],
};
const parameter = { key: "material", kind: "text", name_i18n: { cs: "Materiál" } };
const product = {
  status: "draft",
  translations: [{ locale: "cs", name: "Lněné tričko", slug: "lnene-tricko" }],
  variants: [{ sku: "LT-01", weight_g: 180 }],
};
const redirect = { from_path: "/stare-tricko", to_path: "/p/lnene-tricko", code: 301 };
const sale = {
  name: "Summer sale",
  discount: { type: "percent", basis_points: 1500 },
  targets: { product_ids: ["PRODUCT_ID"] },
  starts_at: "2027-06-01T00:00:00Z",
  ends_at: "2027-06-08T00:00:00Z",
};
const address = {
  name: "Jana Nováková",
  street: "Dlouhá 12",
  city: "Praha",
  postal_code: "11000",
  country: "CZ",
  phone: "+420601123456",
};
const order = {
  market_id: "MARKET_ID",
  lines: [{ variant_id: "VARIANT_ID", quantity: 1 }],
  contact: { email: "jana@example.com", phone: "+420601123456" },
  addresses: { billing: address },
  shipping: { method_id: "SHIPPING_METHOD_ID" },
  payment: { method: "bank_transfer" },
};

export const bodies: Record<string, unknown> = {
  create_upload: { content_type: "image/jpeg", filename: "shirt.jpg", size: 184320 },
  create_category: category,
  update_category: category,
  move_category: { parent_id: "OTHER_CATEGORY_ID", position: 0 },
  create_collection: collection,
  update_collection: collection,
  create_coupon: coupon,
  update_coupon: { ...coupon, usage_limit: 100 },
  create_document: { kind: "packing_slips", order_ids: ["ORDER_ID"] },
  update_settings: { track: true, allow_backorder: false },
  adjust: { on_hand: 24, note: "Counted in the warehouse" },
  put_menu: {
    items: [{ label_i18n: { cs: "Trička" }, link: { type: "category", id: "CATEGORY_ID" } }],
  },
  create_order: { order, total_minor: 57900, currency: "CZK" },
  preview_order: order,
  add_note: { note: "Handed to the warehouse" },
  create_label: { weight_g: 450 },
  update_address: address,
  create_page: page,
  update_page: page,
  create_parameter: parameter,
  update_parameter: { ...parameter, filterable: true },
  create_price_list: { code: "wholesale", name: "Wholesale", currency: "CZK" },
  update_price_list: { name: "Wholesale", market_ids: [] },
  upsert_prices: { items: [{ variant_id: "VARIANT_ID", amount_minor: 49900 }] },
  create_product: product,
  replace_product: { ...product, variants: [{ id: "VARIANT_ID", sku: "LT-01", weight_g: 180 }] },
  set_product_size_guide: { ids: ["PRODUCT_ID"], size_guide_id: "PAGE_ID" },
  set_product_status: { ids: ["PRODUCT_ID"], status: "active" },
  create_redirect: redirect,
  update_redirect: { ...redirect, code: 302 },
  create_sale: sale,
  update_sale: { ...sale, name: "Summer sale, second week" },
  switch_preset: { preset: "PRESET" },
};
