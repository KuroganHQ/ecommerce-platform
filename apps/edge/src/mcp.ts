import { createMcpHandler, McpServer } from "@modelcontextprotocol/server";
import { z } from "zod";

const PER_PAGE = 10;
const MAX_ITEMS = 20;
const VARIANTS_PER_PAGE = 100;
const MAX_PARAMETERS = 50;
const MAX_PAGES = 50;
const MAX_DESCRIPTION = 4_000;
const MAX_PAGE_TEXT = 20_000;

export type StorefrontCall = (
  path: string,
  init?: { method?: string; cart?: string; body?: unknown },
) => Promise<Response>;

interface Money {
  formatted: string;
}
interface Link {
  label: string;
  href: string;
}
interface Shop {
  name: string;
  locale: string;
  currency: string;
  base_path: string;
  free_shipping_threshold?: Money | null;
  legal_pages: Link[];
  menus: Record<"main" | "footer", (Link & { children: Link[] })[]>;
  trust: {
    delivery: string;
    returns: string;
    payment_methods: { label: string }[];
    carriers: { label: string }[];
  };
}
interface Found {
  total: number;
  page: number;
  total_pages: number;
  items: {
    variant_id: string;
    name: string;
    slug: string;
    brand?: string | null;
    price: Money;
    in_stock: boolean;
  }[];
}
interface ProductPage {
  delivery_estimate?: { from: string; to: string } | null;
  product: {
    name: string;
    slug: string;
    brand?: string | null;
    description_html: string;
    options: { code: string; name: string; values: { code: string; name: string }[] }[];
    parameters: { name: string; value: string }[];
    variants: {
      id: string;
      sku: string;
      options: Record<string, string>;
      price: Money;
      reference_price?: Money | null;
      discount_percent?: number | null;
      unit_price?: { price: Money; unit: string } | null;
      stock: string;
    }[];
  };
}
type Block =
  | { type: "heading"; text: string }
  | { type: "rich_text"; html: string }
  | { type: "image"; caption: string }
  | { type: "button"; label: string }
  | { type: "product_grid"; title: string }
  | { type: "faq"; items: { question: string; answer_html: string }[] };
interface Cart {
  lines: {
    variant_id: string;
    product_name: string;
    variant_label: string;
    slug: string;
    quantity: number;
    unit_price: Money;
    total: Money;
    stock: string;
    available: boolean;
  }[];
  item_count: number;
  discount: Money;
  total: Money;
  free_shipping_remaining?: Money | null;
}

class Refused extends Error {
  readonly answer: { error: string; detail?: string | undefined };
  constructor(error: string, detail?: string) {
    super(error);
    this.answer = { error, detail };
  }
}

const result = (data: unknown, isError = false) => ({
  content: [{ type: "text" as const, text: JSON.stringify(data) }],
  isError,
});

const ENTITIES: Record<string, string> = { amp: "&", lt: "<", gt: ">", quot: '"', nbsp: " " };
const plain = (html: string) =>
  html
    .replace(/<br\s*\/?>|<\/(?:p|li|h[1-6]|tr|div|blockquote)>/gi, "\n")
    .replace(/<[^>]*>/g, "")
    .replace(/&(?:#(\d{1,6})|([a-z]{2,4}));/g, (all, code, name) =>
      code ? String.fromCodePoint(Number(code)) : (ENTITIES[name] ?? all),
    )
    .replace(/\n{2,}/g, "\n")
    .trim();

const blockText = (b: Block): string => {
  switch (b.type) {
    case "heading":
      return b.text;
    case "rich_text":
      return plain(b.html);
    case "image":
      return b.caption;
    case "button":
      return b.label;
    case "product_grid":
      return b.title;
    case "faq":
      return b.items.map((i) => `${i.question}\n${plain(i.answer_html)}`).join("\n");
    default:
      return "";
  }
};

const slug = z
  .string()
  .max(200)
  .regex(/^[a-z0-9][a-z0-9-]*$/);
const cartId = z
  .string()
  .regex(/^[0-9a-f]{64}$/)
  .describe("The cart_id that update_cart returned");

const READS = { readOnlyHint: true, openWorldHint: false };
const WRITES = { readOnlyHint: false, destructiveHint: false, openWorldHint: false };

function shopServer(
  shop: Shop,
  origin: string,
  checkoutLanguage: string | null,
  call: StorefrontCall,
) {
  const server = new McpServer(
    { name: "shop", title: shop.name, version: "1.0.0" },
    { capabilities: { tools: { listChanged: false } } },
  );
  const url = (path: string) => `${origin}${shop.base_path}${path}`;

  async function ask<T>(
    path: string,
    init?: Parameters<StorefrontCall>[1],
    missing = "not_found",
  ): Promise<T> {
    const res = await call(path, init);
    if (res.ok) return (await res.json()) as T;
    const p = (await res.json().catch(() => null)) as { code?: string; detail?: string } | null;
    if (res.status === 404) throw new Refused(missing);
    if (res.status >= 500 || !p?.code) throw new Refused("shop_unavailable");
    throw new Refused(p.code, p.detail);
  }
  const answer = async (data: () => Promise<unknown>) => {
    try {
      return result(await data());
    } catch (err) {
      return result(err instanceof Refused ? err.answer : { error: "shop_unavailable" }, true);
    }
  };
  const onCart = (id: string, path = "", method = "GET", body?: unknown) =>
    ask<Cart>(`/cart${path}`, { method, cart: id, body }, "cart_not_found");
  const cartView = (id: string, c: Cart) => ({
    cart_id: id,
    lines: c.lines.map((l) => ({
      variant_id: l.variant_id,
      name: l.product_name,
      variant: l.variant_label || undefined,
      url: url(`/p/${l.slug}`),
      quantity: l.quantity,
      unit_price: l.unit_price.formatted,
      total: l.total.formatted,
      stock: l.stock,
      available: l.available,
    })),
    item_count: c.item_count,
    discount: c.discount.formatted,
    total: c.total.formatted,
    free_shipping_remaining: c.free_shipping_remaining?.formatted,
  });

  server.registerTool(
    "search_products",
    {
      title: "Search products",
      description: `Searches this shop's products by words. Returns ${PER_PAGE} per page with the current price (VAT included) of one variant and its variant_id, and whether any variant of the product can be bought now. get_product has the stock of each variant.`,
      inputSchema: z.object({
        query: z.string().trim().min(1).max(200),
        page: z.number().int().min(1).max(100).default(1),
        sort: z.enum(["relevance", "price_asc", "price_desc", "newest"]).default("relevance"),
      }),
      annotations: READS,
    },
    ({ query, page, sort }) =>
      answer(async () => {
        const q = new URLSearchParams({
          q: query,
          page: String(page),
          per_page: String(PER_PAGE),
          sort,
        });
        const found = await ask<Found>(`/search?${q}`);
        return {
          total: found.total,
          page: found.page,
          total_pages: found.total_pages,
          products: found.items.map((h) => ({
            name: h.name,
            slug: h.slug,
            brand: h.brand ?? undefined,
            url: url(`/p/${h.slug}`),
            variant_id: h.variant_id,
            price: h.price.formatted,
            any_variant_in_stock: h.in_stock,
          })),
        };
      }),
  );

  server.registerTool(
    "get_product",
    {
      title: "Read a product",
      description: `Reads one product by its slug: description, parameters, expected delivery dates, and its variants with their variant_id, price (VAT included) and stock, ${VARIANTS_PER_PAGE} per page.`,
      inputSchema: z.object({
        slug,
        variants_page: z.number().int().min(1).max(100).default(1),
      }),
      annotations: READS,
    },
    (args) =>
      answer(async () => {
        const { product: p, delivery_estimate } = await ask<ProductPage>(
          `/pages/product/${args.slug}`,
        );
        const description = plain(p.description_html);
        const from = (args.variants_page - 1) * VARIANTS_PER_PAGE;
        const named = (chosen: Record<string, string>) =>
          Object.fromEntries(
            p.options
              .filter((o) => chosen[o.code] !== undefined)
              .map((o) => [
                o.name,
                o.values.find((v) => v.code === chosen[o.code])?.name ?? chosen[o.code],
              ]),
          );
        return {
          name: p.name,
          slug: p.slug,
          brand: p.brand ?? undefined,
          url: url(`/p/${p.slug}`),
          description: description.slice(0, MAX_DESCRIPTION),
          description_truncated: description.length > MAX_DESCRIPTION || undefined,
          parameters: Object.fromEntries(
            p.parameters.slice(0, MAX_PARAMETERS).map((x) => [x.name, x.value]),
          ),
          delivery: delivery_estimate ?? undefined,
          variants: p.variants.slice(from, from + VARIANTS_PER_PAGE).map((v) => ({
            variant_id: v.id,
            sku: v.sku,
            options: named(v.options),
            price: v.price.formatted,
            lowest_price_30_days: v.reference_price?.formatted,
            discount_percent: v.discount_percent ?? undefined,
            unit_price: v.unit_price
              ? `${v.unit_price.price.formatted} / ${v.unit_price.unit}`
              : undefined,
            stock: v.stock,
          })),
          variants_total: p.variants.length,
          variants_page: args.variants_page,
          variants_total_pages: Math.ceil(p.variants.length / VARIANTS_PER_PAGE),
        };
      }),
  );

  server.registerTool(
    "get_shop_info",
    {
      title: "About the shop",
      description:
        "The shop's name, currency, delivery, returns, payment and shipping methods, and its terms and information pages with the slug that read_page takes.",
      inputSchema: z.object({}),
      annotations: READS,
    },
    () =>
      answer(async () => {
        const prefix = `${shop.base_path}/pages/`;
        const pages = new Map<string, string>();
        const links = [...shop.menus.footer, ...shop.menus.main].flatMap((m) => [m, ...m.children]);
        for (const l of [...shop.legal_pages, ...links]) {
          const at = l.href.startsWith(prefix) ? l.href.slice(prefix.length) : "";
          if (slug.safeParse(at).success && !pages.has(at)) pages.set(at, l.label);
        }
        return {
          name: shop.name,
          url: url("/"),
          language: shop.locale,
          currency: shop.currency,
          delivery: shop.trust.delivery || undefined,
          returns: shop.trust.returns || undefined,
          free_shipping_from: shop.free_shipping_threshold?.formatted,
          payment_methods: shop.trust.payment_methods.map((m) => m.label),
          shipping_methods: shop.trust.carriers.map((c) => c.label),
          pages: [...pages].slice(0, MAX_PAGES).map(([at, title]) => ({ title, slug: at })),
        };
      }),
  );

  server.registerTool(
    "read_page",
    {
      title: "Read a page",
      description:
        "Reads the text of one page of the shop, such as its terms, returns or delivery. Slugs come from get_shop_info.",
      inputSchema: z.object({ slug }),
      annotations: READS,
    },
    (args) =>
      answer(async () => {
        const page = await ask<{ title: string; blocks: Block[] }>(`/pages/cms/${args.slug}`);
        const text = page.blocks.map(blockText).filter(Boolean).join("\n");
        return {
          title: page.title,
          url: url(`/pages/${args.slug}`),
          text: text.slice(0, MAX_PAGE_TEXT),
          truncated: text.length > MAX_PAGE_TEXT || undefined,
        };
      }),
  );

  server.registerTool(
    "update_cart",
    {
      title: "Fill or change a cart",
      description: `Sets how many pieces of each variant are in a cart; 0 removes it, variants not named stay. Without cart_id it makes a new cart and returns its cart_id. A cart lasts 30 days without use. Up to ${MAX_ITEMS} variants at once. The total is without shipping. Nothing is ordered or reserved.`,
      inputSchema: z.object({
        cart_id: cartId.optional(),
        items: z
          .array(
            z.object({
              variant_id: z.uuid().describe("From search_products or get_product"),
              quantity: z.number().int().min(0).max(999),
            }),
          )
          .min(1)
          .max(MAX_ITEMS),
      }),
      annotations: { ...WRITES, idempotentHint: true },
    },
    async ({ cart_id, items }) => {
      const refused: unknown[] = [];
      const done = await answer(async () => {
        let id = cart_id;
        if (!id) {
          const made = await call("/cart", { method: "POST" });
          await made.body?.cancel();
          if (made.status === 429) throw new Refused("rate_limited");
          id = cartId.safeParse(made.headers.get("x-cart-token")).data;
          if (!made.ok || !id) throw new Refused("shop_unavailable");
        }
        let cart = await onCart(id);
        for (const { variant_id, quantity } of items) {
          try {
            cart = await onCart(id, `/variants/${variant_id}`, "PUT", { quantity });
          } catch (err) {
            if (!(err instanceof Refused)) throw err;
            refused.push({ variant_id, ...err.answer });
          }
        }
        return { ...cartView(id, cart), refused: refused.length ? refused : undefined };
      });
      return { ...done, isError: done.isError || refused.length === items.length };
    },
  );

  server.registerTool(
    "get_cart",
    {
      title: "Read a cart",
      description:
        "Reads a cart with the shop's current prices (VAT included, without shipping) and stock.",
      inputSchema: z.object({ cart_id: cartId }),
      annotations: READS,
    },
    ({ cart_id }) => answer(async () => cartView(cart_id, await onCart(cart_id))),
  );

  server.registerTool(
    "create_checkout_link",
    {
      title: "Hand the cart to the shopper",
      description:
        "Makes a link for the shopper that opens a copy of the cart in the shop's own checkout, where the shopper chooses delivery, pays and orders. It works once and expires within an hour. Later changes to the cart need a new link.",
      inputSchema: z.object({ cart_id: cartId }),
      annotations: WRITES,
    },
    ({ cart_id }) =>
      answer(async () => {
        const link = await ask<{ url: string; expires_at: string }>(
          "/cart/link",
          { method: "POST", cart: cart_id },
          "cart_not_found",
        );
        return {
          url: checkoutLanguage ? `${link.url}&lang=${checkoutLanguage}` : link.url,
          expires_at: link.expires_at,
        };
      }),
  );
  return server;
}

export async function serveMcp(
  req: Request,
  message: unknown,
  at: { origin: string; checkoutLanguage: string | null },
  call: StorefrontCall,
  onerror: (err: Error) => void,
): Promise<Response> {
  const admitted = await call("/shop");
  if (!admitted.ok) {
    await admitted.body?.cancel();
    const wait = admitted.headers.get("retry-after");
    return new Response(null, {
      status: admitted.status === 429 ? 429 : 502,
      headers: { "cache-control": "no-store", ...(wait ? { "retry-after": wait } : {}) },
    });
  }
  const shop = (await admitted.json()) as Shop;
  const handler = createMcpHandler(() => shopServer(shop, at.origin, at.checkoutLanguage, call), {
    maxSubscriptions: 0,
    onerror,
  });
  const res = await handler.fetch(req, { parsedBody: message });
  const headers = new Headers(res.headers);
  headers.set("cache-control", "no-store");
  headers.set("x-content-type-options", "nosniff");
  return new Response(res.body, { status: res.status, headers });
}
