/** The shop behind the Shopify stand-in, in the shapes of `fixtures/shopify/schema.graphql`. */
export type Entity = Record<string, unknown> & { id: string };

const PICTURES = process.env.SHOPIFY_PICTURES_URL ?? "http://mocks:4010/images/demo";
const SITE = "https://juniper.example";
export const WAREHOUSE = "gid://shopify/Location/401";
export const SHOWROOM = "gid://shopify/Location/402";

const gid = (type: string, id: number) => `gid://shopify/${type}/${id}`;
const bag = (amount: string) => ({ shopMoney: { amount, currencyCode: "CZK" } });
const inEnglish = (words: Record<string, string>) => ({
  en: Object.entries(words).map(([key, value]) => ({ key, value })),
});

interface VariantOf {
  id: number;
  sku?: string;
  barcode?: string;
  values?: string[];
  price: string;
  compareAt?: string;
  stock?: [number, number];
  untracked?: boolean;
  untaxed?: boolean;
  sellsOn?: boolean;
  weight?: [number, string];
  picture?: number;
}

const variant = (v: VariantOf) => ({
  __typename: "ProductVariant",
  id: gid("ProductVariant", v.id),
  sku: v.sku ?? null,
  barcode: v.barcode ?? null,
  price: v.price,
  compareAtPrice: v.compareAt ?? null,
  taxable: !v.untaxed,
  inventoryPolicy: v.sellsOn ? "CONTINUE" : "DENY",
  inventoryQuantity: v.stock ? v.stock[0] + v.stock[1] : 0,
  selectedOptions: (v.values ?? ["Default Title"]).map((value) => ({ value })),
  media: v.picture ? [{ __typename: "MediaImage", id: gid("MediaImage", v.picture) }] : [],
  inventoryItem: {
    tracked: !v.untracked,
    measurement: { weight: v.weight ? { value: v.weight[0], unit: v.weight[1] } : null },
    levels: v.stock ? { [WAREHOUSE]: v.stock[0], [SHOWROOM]: v.stock[1] } : {},
  },
});

const picture = (id: number, file: string, altText: string | null = null) => ({
  __typename: "MediaImage",
  id: gid("MediaImage", id),
  image: { url: `${PICTURES}/${file}`, altText },
});

interface ProductOf {
  id: number;
  handle: string;
  title: string;
  html?: string;
  status?: string;
  online?: boolean;
  giftCard?: boolean;
  seo?: [string, string];
  options?: string[];
  collections?: number[];
  media?: unknown[];
  variants: VariantOf[];
  translations?: Record<string, { key: string; value: string }[]>;
}

const product = (p: ProductOf): Entity => ({
  id: gid("Product", p.id),
  handle: p.handle,
  title: p.title,
  descriptionHtml: p.html ?? "",
  vendor: "Juniper Kiln",
  status: p.status ?? "ACTIVE",
  isGiftCard: p.giftCard ?? false,
  onlineStoreUrl: p.online === false ? null : `${SITE}/products/${p.handle}`,
  hasOnlyDefaultVariant: !p.options,
  seo: { title: p.seo?.[0] ?? null, description: p.seo?.[1] ?? null },
  options: (p.options ?? ["Title"]).map((name) => ({ name })),
  get collections() {
    return collections.filter((c) => p.collections?.some((id) => c.id === gid("Collection", id)));
  },
  media: p.media ?? [],
  variants: p.variants.map(variant),
  translations: p.translations ?? {},
});

const TEE: VariantOf = { id: 0, price: "490.00", weight: [0.18, "KILOGRAMS"] };
const products: Entity[] = [
  product({
    id: 101,
    handle: "tricko-basic",
    title: "Tričko Basic",
    html: '<p>Měkká bavlna.</p><p><img src="https://cdn.shopify.example/s/files/strih.jpg"></p>',
    seo: ["Bavlněné tričko Basic", "Tričko z biobavlny, šité v Brně."],
    options: ["Barva", "Velikost"],
    collections: [601, 602],
    media: [
      picture(301, "tee-ink.jpg", "Modré tričko"),
      {
        __typename: "Video",
        id: gid("Video", 302),
      },
      picture(303, "tee-sand.jpg"),
    ],
    variants: [
      {
        ...TEE,
        id: 201,
        sku: "0006-B",
        barcode: "4006381333931",
        values: ["Modrá", "S"],
        stock: [6, 2],
        picture: 301,
      },
      { ...TEE, id: 202, sku: "TEE-INK-M", values: ["Modrá", "M"], stock: [3, 0], picture: 301 },
      { ...TEE, id: 203, sku: "TEE-INK-L", values: ["Modrá", "L"], stock: [0, 0], picture: 301 },
      {
        ...TEE,
        id: 204,
        sku: "TEE-SAND-S",
        values: ["Písková", "S"],
        stock: [-2, 1],
        picture: 303,
        price: "390.00",
        compareAt: "490.00",
      },
      {
        ...TEE,
        id: 205,
        sku: "TEE-SAND-M",
        values: ["Písková", "M"],
        stock: [4, 0],
        picture: 303,
        compareAt: "490.00",
      },
      { ...TEE, id: 206, sku: "TEE-SAND-L", values: ["Písková", "L"], stock: [1, 1], picture: 303 },
    ],
    translations: inEnglish({
      title: "Basic tee",
      body_html: "<p>Soft cotton.</p>",
      handle: "basic-tee",
      meta_title: "Basic cotton tee",
    }),
  }),
  product({
    id: 102,
    handle: "ksiltovka",
    title: "Kšiltovka",
    collections: [601],
    media: [picture(304, "cap-olive.jpg", "Olivová kšiltovka")],
    variants: [
      {
        id: 207,
        sku: "CAP-1",
        price: "350.00",
        stock: [1, 0],
        sellsOn: true,
        weight: [3, "OUNCES"],
      },
    ],
  }),
  product({
    id: 103,
    handle: "taska",
    title: "Plátěná taška",
    media: [picture(305, "bag-natural.jpg")],
    variants: [{ id: 208, price: "190.00", untracked: true, untaxed: true }],
  }),
  product({
    id: 104,
    handle: "darkova-karta",
    title: "Dárková karta",
    giftCard: true,
    variants: [{ id: 209, price: "500.00", untracked: true }],
  }),
  product({
    id: 105,
    handle: "zimni-mikina",
    title: "Zimní mikina",
    status: "DRAFT",
    online: false,
    media: [picture(306, "hoodie-ash.jpg")],
    variants: [{ id: 210, sku: "HOOD-1", price: "1290.00", stock: [5, 0] }],
  }),
  product({
    id: 106,
    handle: "velkoobchodni-balik",
    title: "Velkoobchodní balík",
    online: false,
    variants: [{ id: 211, sku: "B2B-1", price: "9900.00", stock: [2, 0] }],
  }),
  product({
    id: 107,
    handle: "tajny-produkt",
    title: "Produkt na přímý odkaz",
    status: "UNLISTED",
    variants: [{ id: 212, sku: "SECRET-1", price: "99.00", stock: [9, 0] }],
  }),
];

interface CollectionOf {
  id: number;
  handle: string;
  title: string;
  html?: string;
  smart?: boolean;
  published?: number;
  image?: string;
  translations?: Record<string, { key: string; value: string }[]>;
}
const collection = (c: CollectionOf): Entity => ({
  id: gid("Collection", c.id),
  handle: c.handle,
  title: c.title,
  descriptionHtml: c.html ?? "",
  seo: { title: null, description: null },
  image: c.image ? { url: `${PICTURES}/${c.image}`, altText: null } : null,
  sources: c.smart ? [{ __typename: "CollectionConditionsSource" }] : [],
  resourcePublicationsCount: { count: c.published ?? 1, precision: "EXACT" },
  translations: c.translations ?? {},
});
const collections: Entity[] = [
  collection({
    id: 601,
    handle: "obleceni",
    title: "Oblečení",
    html: "<p>Na každý den.</p>",
    image: "tee-forest.jpg",
    translations: inEnglish({ title: "Clothing", handle: "clothing" }),
  }),
  collection({ id: 602, handle: "novinky", title: "Novinky", smart: true }),
  collection({ id: 603, handle: "velkoobchod", title: "Velkoobchod", published: 0 }),
];

const PRAGUE = {
  id: gid("MailingAddress", 801),
  name: "Jana Nováková",
  company: null,
  address1: "Dlouhá 12",
  address2: "3. patro",
  city: "Praha",
  zip: "110 00",
  countryCodeV2: "CZ",
  phone: "+420 601 000 001",
};
const BRNO = {
  ...PRAGUE,
  id: gid("MailingAddress", 802),
  company: "Keramika s.r.o.",
  address1: "Veveří 3",
  address2: null,
  city: "Brno",
  zip: "602 00",
  phone: null,
};

const customer = (
  id: number,
  [firstName, lastName]: [string | null, string | null],
  email: [string, string, string?] | null,
  more: {
    addresses?: (typeof PRAGUE | typeof BRNO)[];
    default?: string;
    locale?: string;
    phone?: string;
  } = {},
): Entity => ({
  id: gid("Customer", id),
  firstName,
  lastName,
  locale: more.locale ?? "cs",
  defaultEmailAddress: email && {
    emailAddress: email[0],
    marketingState: email[1],
    marketingOptInLevel: email[1] === "SUBSCRIBED" ? "CONFIRMED_OPT_IN" : null,
    marketingUpdatedAt: email[2] ?? null,
  },
  defaultPhoneNumber: more.phone ? { phoneNumber: more.phone } : null,
  defaultAddress: more.default ? { id: more.default } : null,
  addressesV2: more.addresses ?? [],
});
const customers: Entity[] = [
  customer(501, ["Jana", "Nováková"], ["jana@example.com", "SUBSCRIBED", "2026-03-01T09:30:00Z"], {
    addresses: [BRNO, PRAGUE],
    default: PRAGUE.id,
    phone: "+420601000001",
  }),
  customer(502, ["Petr", null], ["petr@example.com", "UNSUBSCRIBED", "2026-08-11T18:00:00Z"]),
  customer(503, ["Eva", "Malá"], ["eva@example.com", "NOT_SUBSCRIBED"], { locale: "en" }),
  customer(504, [null, null], ["tom@example.com", "PENDING", "2026-11-20T10:00:00Z"]),
  customer(505, ["Karel", "Bezmailu"], null, { phone: "+420601000005" }),
  customer(506, ["Ida", "Stará"], ["ida@example.com", "SUBSCRIBED"]),
];

interface LineOf {
  name: string;
  sku?: string;
  quantity: number;
  product?: number;
  price: string;
  off?: string[];
}
const line = (l: LineOf) => ({
  name: l.name,
  sku: l.sku ?? null,
  quantity: l.quantity,
  product: l.product ? { id: gid("Product", l.product) } : null,
  originalUnitPriceSet: bag(l.price),
  discountAllocations: (l.off ?? []).map((amount) => ({ allocatedAmountSet: bag(amount) })),
});
const order = (id: number, number: number, more: Record<string, unknown>): Entity => ({
  id: gid("Order", id),
  name: `#${number}`,
  number,
  test: false,
  closed: true,
  processedAt: "2026-12-10T14:13:52Z",
  cancelledAt: null,
  displayFinancialStatus: "PAID",
  displayFulfillmentStatus: "FULFILLED",
  email: "jana@example.com",
  phone: null,
  note: null,
  currencyCode: "CZK",
  paymentGatewayNames: ["Shopify Payments"],
  customer: { id: gid("Customer", 501) },
  billingAddress: PRAGUE,
  shippingAddress: PRAGUE,
  totalTaxSet: bag("0.00"),
  totalDiscountsSet: bag("0.00"),
  shippingLine: null,
  refunds: [],
  lineItems: [],
  ...more,
});
/** `old` orders are hidden from a key without `read_all_orders`. */
const orders: Entity[] = [
  order(7001, 1001, {
    old: true,
    processedAt: "2025-02-03T08:00:00Z",
    totalPriceSet: bag("490.00"),
    totalTaxSet: bag("85.04"),
    lineItems: [
      line({
        name: "Tričko Basic - Modrá / S",
        sku: "0006-B",
        quantity: 1,
        product: 101,
        price: "490.00",
      }),
    ],
  }),
  order(7002, 1002, {
    old: true,
    processedAt: "2025-06-10T08:00:00Z",
    email: null,
    customer: null,
    billingAddress: null,
    shippingAddress: null,
    totalPriceSet: bag("350.00"),
    lineItems: [line({ name: "Kšiltovka", sku: "CAP-1", quantity: 1, price: "350.00" })],
  }),
  order(7003, 1003, {
    displayFinancialStatus: "PARTIALLY_REFUNDED",
    note: "Prosím zabalit jako dárek.",
    shippingAddress: BRNO,
    totalPriceSet: bag("1039.00"),
    totalTaxSet: bag("180.32"),
    totalDiscountsSet: bag("30.00"),
    shippingLine: { title: "Zásilkovna", discountedPriceSet: bag("89.00") },
    lineItems: [
      line({
        name: "Tričko Basic - Modrá / S",
        sku: "0006-B",
        quantity: 2,
        product: 101,
        price: "390.00",
        off: ["20.00", "5.00"],
      }),
      line({ name: "Plátěná taška", quantity: 1, product: 103, price: "200.00", off: ["5.00"] }),
    ],
    refunds: [
      {
        createdAt: "2026-12-15T15:05:01Z",
        note: "Jeden kus vrácen",
        totalRefundedSet: bag("377.50"),
      },
      { createdAt: "2026-12-15T15:06:00Z", note: null, totalRefundedSet: bag("0.00") },
    ],
  }),
  order(7004, 1004, {
    closed: false,
    displayFinancialStatus: "PENDING",
    displayFulfillmentStatus: "UNFULFILLED",
    paymentGatewayNames: ["Cash on Delivery (COD)"],
    totalPriceSet: bag("3500.00"),
    lineItems: Array.from({ length: 10 }, (_, n) =>
      line({
        name: `Kšiltovka ${n + 1}`,
        sku: "CAP-1",
        quantity: 1,
        product: 102,
        price: "350.00",
      }),
    ),
  }),
  order(7005, 1005, {
    cancelledAt: "2026-12-20T09:00:00Z",
    displayFinancialStatus: "VOIDED",
    displayFulfillmentStatus: "UNFULFILLED",
    totalPriceSet: bag("190.00"),
    lineItems: [line({ name: "Plátěná taška", quantity: 1, product: 103, price: "190.00" })],
  }),
  order(7006, 1006, { test: true, totalPriceSet: bag("1.00") }),
];

const metafield = (value?: string) => (value ? { value } : null);
const pages: Entity[] = [
  {
    id: gid("Page", 710),
    handle: "pece-o-pradlo",
    title: "Péče o prádlo",
    body: '<p>Perte na 30 °C.</p><p><a href="/products/tricko-basic">Tričko</a></p>',
    publishedAt: "2026-02-01T10:00:00Z",
    title_tag: metafield("Jak prát bavlnu"),
    translations: inEnglish({ title: "Laundry care", body_html: "<p>Wash at 30 °C.</p>" }),
  },
  {
    id: gid("Page", 711),
    handle: "koncept",
    title: "Rozepsaná stránka",
    body: "",
    publishedAt: null,
  },
  {
    id: gid("Page", 712),
    handle: "jaro",
    title: "Jarní kolekce",
    body: "<p>Brzy.</p>",
    publishedAt: "2099-03-01T08:00:00Z",
  },
];
const articles: Entity[] = [
  {
    id: gid("Article", 710),
    handle: "zimni-glazury",
    title: "Zimní barvy",
    body: "<p>Nové barvy jsou tady.</p>",
    summary: "<p>Co je nového.</p>",
    publishedAt: "2026-12-01T10:00:00Z",
    blog: { handle: "novinky" },
    image: { url: `${PICTURES}/hoodie-clay.jpg`, altText: "Mikina" },
    translations: inEnglish({ title: "Winter colours", summary_html: "<p>What is new.</p>" }),
  },
];

const item = (
  title: string,
  type: string,
  url: string | null,
  resource?: string,
  items: unknown[] = [],
) => ({
  title,
  type,
  url,
  resourceId: resource ?? null,
  items,
});
const menus: Entity[] = [
  {
    id: gid("Menu", 901),
    handle: "main-menu",
    title: "Hlavní menu",
    items: [
      item("Domů", "FRONTPAGE", "/"),
      item("Oblečení", "COLLECTION", "/collections/obleceni", gid("Collection", 601), [
        item("Tričko Basic", "PRODUCT", "/products/tricko-basic", gid("Product", 101)),
      ]),
      item("Blog", "BLOG", "/blogs/novinky", gid("Blog", 720)),
      item("Všechny produkty", "CATALOG", "/collections/all"),
      item("Zimní barvy", "ARTICLE", "/blogs/novinky/zimni-glazury", gid("Article", 710)),
    ],
  },
  {
    id: gid("Menu", 902),
    handle: "footer",
    title: "Patička",
    items: [
      item("Péče o prádlo", "PAGE", "/pages/pece-o-pradlo", gid("Page", 710)),
      item("Instagram", "HTTP", "https://instagram.example/juniper"),
    ],
  },
  { id: gid("Menu", 903), handle: "vanocni-menu", title: "Vánoční menu", items: [] },
];

const ALL = { __typename: "DiscountBuyerSelectionAll" };
const codes = (...list: [string, number][]) =>
  list.map(([code, asyncUsageCount]) => ({ code, asyncUsageCount }));
const NOTHING_ELSE = { orderDiscounts: false, productDiscounts: false, shippingDiscounts: false };
const basic = (id: number, title: string, more: Record<string, unknown>): Entity => ({
  id: gid("DiscountCodeNode", id),
  discount: {
    __typename: "DiscountCodeBasic",
    title,
    status: "ACTIVE",
    startsAt: "2026-12-01T10:00:00Z",
    endsAt: null,
    usageLimit: null,
    appliesOncePerCustomer: false,
    combinesWith: NOTHING_ELSE,
    context: ALL,
    minimumRequirement: null,
    codes: codes([title, 0]),
    ...more,
  },
});
const gets = (value: Record<string, unknown>, items = "AllDiscountItems") => ({
  customerGets: { appliesOnOneTimePurchase: true, items: { __typename: items }, value },
});
const percent = (percentage: number) => ({ __typename: "DiscountPercentage", percentage });
const fixed = (amount: string, appliesOnEachItem = false) => ({
  __typename: "DiscountAmount",
  appliesOnEachItem,
  amount: { amount, currencyCode: "CZK" },
});
const discounts: Entity[] = [
  basic(811, "VITEJ15", {
    ...gets(percent(0.15)),
    usageLimit: 100,
    endsAt: "2099-12-31T22:59:59Z",
    codes: codes(["VITEJ15", 12]),
  }),
  basic(812, "STOVKA", {
    ...gets(fixed("100.0")),
    minimumRequirement: {
      __typename: "DiscountMinimumSubtotal",
      greaterThanOrEqualToSubtotal: { amount: "1000.0", currencyCode: "CZK" },
    },
    codes: codes(["STOVKA", 0], ["STOVKA-JANA", 1]),
  }),
  {
    id: gid("DiscountCodeNode", 813),
    discount: {
      __typename: "DiscountCodeFreeShipping",
      title: "DOPRAVA",
      status: "ACTIVE",
      startsAt: "2026-12-01T10:00:00Z",
      endsAt: null,
      usageLimit: null,
      appliesOncePerCustomer: false,
      appliesOnOneTimePurchase: true,
      combinesWith: NOTHING_ELSE,
      context: ALL,
      minimumRequirement: null,
      destinationSelection: { __typename: "DiscountCountryAll" },
      maximumShippingPrice: null,
      codes: codes(["DOPRAVA", 3]),
    },
  },
  basic(814, "JEDNOU", { ...gets(percent(0.1)), appliesOncePerCustomer: true }),
  basic(815, "JENTRICKA", gets(percent(0.1), "DiscountProducts")),
  basic(816, "KAZDYKUS", gets(fixed("10.0", true))),
  basic(817, "VIP", { ...gets(percent(0.2)), context: { __typename: "DiscountCustomerSegments" } }),
  basic(818, "TRIKUSY", {
    ...gets(percent(0.1)),
    minimumRequirement: { __typename: "DiscountMinimumQuantity" },
  }),
  basic(819, "SPOLU", {
    ...gets(percent(0.1)),
    combinesWith: { ...NOTHING_ELSE, shippingDiscounts: true },
  }),
  basic(820, "LONI", { ...gets(percent(0.1)), status: "EXPIRED" }),
  basic(821, "VYCERPANO", { ...gets(percent(0.1)), usageLimit: 5, codes: codes(["VYCERPANO", 5]) }),
  {
    id: gid("DiscountAutomaticNode", 822),
    discount: { __typename: "DiscountAutomaticBasic", title: "Víkendová sleva" },
  },
  {
    id: gid("DiscountCodeNode", 823),
    discount: { __typename: "DiscountCodeBxgy", title: "2PLUS1" },
  },
];

const redirects: Entity[] = [
  { id: gid("UrlRedirect", 714), path: "/products/modre-tricko", target: "/products/tricko-basic" },
  { id: gid("UrlRedirect", 715), path: "/denik", target: "/blogs/novinky" },
  { id: gid("UrlRedirect", 716), path: "/ig", target: "https://instagram.example/juniper" },
];

export const SHOP = {
  name: "Juniper Kiln",
  currencyCode: "CZK",
  taxesIncluded: true,
  primaryDomain: { host: "juniper.example" },
};
export const LOCALES = [
  { locale: "cs", primary: true },
  { locale: "en", primary: false },
];
export const LOCATIONS = [
  { id: WAREHOUSE, name: "Sklad" },
  { id: SHOWROOM, name: "Prodejna" },
];
export const ENTITIES = {
  products,
  collections,
  customers,
  orders,
  pages,
  articles,
  menus,
  discounts,
  redirects,
};

/** A large shop: `count` more products with two variants and a picture each. */
export const generated = (count: number): Entity[] =>
  Array.from({ length: count }, (_, n) =>
    product({
      id: 100_000 + n,
      handle: `vyrobek-${n}`,
      title: `Výrobek ${n}`,
      html: `<p>Popis výrobku ${n}.</p>`,
      options: ["Velikost"],
      collections: [601],
      media: [picture(200_000 + n, ["tee-ink.jpg", "tee-sand.jpg", "cap-olive.jpg"][n % 3] ?? "")],
      variants: ["S", "M"].map((size, m) => ({
        id: 300_000 + n * 2 + m,
        sku: `GEN-${n}-${size}`,
        values: [size],
        price: `${100 + (n % 900)}.00`,
        stock: [n % 20, 0],
      })),
    }),
  );

const swap = (list: Entity[], id: string, change: (e: Entity) => Entity) =>
  list.map((e) => (e.id === id ? change(e) : e));
const withVariant = (id: string, change: Record<string, unknown>) => (p: Entity) => ({
  ...p,
  variants: (p.variants as Entity[]).map((v) => (v.id === id ? { ...v, ...change } : v)),
});

/** The same shop a week later: what a second run has to bring and what it has to leave alone. */
export const LATER: typeof ENTITIES = {
  ...ENTITIES,
  products: [
    ...swap(
      swap(products, gid("Product", 101), (p) => ({
        ...withVariant(gid("ProductVariant", 201), { price: "520.00" })(p),
        title: "Tričko Basic 2027",
      })),
      gid("Product", 102),
      withVariant(gid("ProductVariant", 207), { inventoryQuantity: 7 }),
    ),
    product({
      id: 108,
      handle: "ponozky",
      title: "Ponožky",
      collections: [601],
      variants: [{ id: 213, sku: "SOCK-1", price: "120.00", stock: [30, 0] }],
    }),
  ],
  customers: [
    ...swap(customers, gid("Customer", 501), (c) => ({
      ...c,
      defaultEmailAddress: {
        emailAddress: "jana@example.com",
        marketingState: "UNSUBSCRIBED",
        marketingOptInLevel: null,
        marketingUpdatedAt: "2026-12-30T10:00:00Z",
      },
    })),
    customer(507, ["Nový", "Zákazník"], ["novy@example.com", "NOT_SUBSCRIBED"]),
  ],
  orders: [
    ...swap(orders, gid("Order", 7004), (o) => ({
      ...o,
      displayFinancialStatus: "PAID",
      displayFulfillmentStatus: "FULFILLED",
    })),
    order(7007, 1007, {
      email: "novy@example.com",
      customer: { id: gid("Customer", 507) },
      totalPriceSet: bag("120.00"),
      lineItems: [
        line({ name: "Ponožky", sku: "SOCK-1", quantity: 1, product: 108, price: "120.00" }),
      ],
    }),
  ],
};
