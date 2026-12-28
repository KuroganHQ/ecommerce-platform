import { env } from "cloudflare:workers";
import type {
  Address,
  AssistantCart,
  Cart,
  CheckoutReceipt,
  CheckoutView,
  ConsentState,
  Customer,
  DocumentLinks,
  NewsletterConfirmation,
  NewsletterPreferences,
  Order,
  OrderAgainView,
  OrderPage,
  ReviewInvitation,
  ShopModel,
  WithdrawalForm,
} from "@platform/storefront-sdk/types";

export function checkoutApi(request: Request) {
  const ctx = request.headers.get("x-platform-ctx") ?? "";
  const get = async <T>(path: string): Promise<T | null> => {
    const res = await env.CHECKOUT.fetch(`https://checkout${path}`, {
      headers: { "x-platform-ctx": ctx },
    });
    // 404: no cart; 401: not signed in.
    if (res.status === 404 || res.status === 401) return null;
    if (!res.ok) throw new Error(`checkout API ${res.status}`);
    return (await res.json()) as T;
  };
  return {
    shop: () => get<ShopModel>("/shop"),
    cart: () => get<Cart>("/cart"),
    me: () => get<Customer>("/customer/me"),
    google: async () => (await get<{ available: boolean }>("/customer/google"))?.available ?? false,
    addresses: async () => (await get<{ items: Address[] }>("/customer/addresses"))?.items ?? [],
    consent: () => get<ConsentState>("/consent"),
    accountConsent: () => get<ConsentState>("/customer/consent"),
    // WP10: the checkout of the handed-off cart, the order page, account orders.
    checkout: () => get<CheckoutView>("/checkout"),
    receipt: () => get<CheckoutReceipt>("/checkout/order"),
    savedAddresses: async () =>
      (await get<{ items: Address[] }>("/checkout/saved-addresses"))?.items ?? [],
    order: (ref: string) =>
      ORDER_REF.test(ref) ? get<Order>(`/orders/${ref}`) : Promise.resolve(null),
    orders: async () => (await get<OrderPage>("/customer/orders"))?.items ?? [],
    customerOrder: (id: string) =>
      /^[0-9a-f-]{36}$/.test(id) ? get<Order>(`/customer/orders/${id}`) : Promise.resolve(null),
    // WP18: newsletter links (capability tokens from the emails; 404 = invalid or used).
    newsletterConfirmation: (token: string) =>
      TOKEN.test(token)
        ? get<NewsletterConfirmation>(`/newsletter/confirmation?token=${token}`)
        : Promise.resolve(null),
    newsletterPreferences: (token: string) =>
      TOKEN.test(token)
        ? get<NewsletterPreferences>(`/newsletter/preferences?t=${token}`)
        : Promise.resolve(null),
    // WP16: the order line behind a review link (404 = invalid, used or expired).
    reviewInvitation: (token: string) =>
      TOKEN.test(token)
        ? get<ReviewInvitation>(`/reviews/invitation?token=${token}`)
        : Promise.resolve(null),
    assistantCart: (token: string) =>
      TOKEN.test(token)
        ? get<AssistantCart>(`/flows/assistant-cart?token=${token}`)
        : Promise.resolve(null),
    withdrawalForm: (token: string) =>
      /^[0-9a-f]{64}$/.test(token)
        ? get<WithdrawalForm>(`/withdrawals/${token}`)
        : Promise.resolve(null),
    withdrawalByGrant: () => get<WithdrawalForm>("/link-grants/withdrawal"),
    orderAgain: (token?: string) =>
      token === undefined
        ? get<OrderAgainView>("/order-again")
        : TOKEN.test(token)
          ? get<OrderAgainView>(`/order-again?token=${token}`)
          : Promise.resolve(null),
    reviewByGrant: () => get<ReviewInvitation>("/link-grants/review"),
    newsletterConfirmationByGrant: () =>
      get<NewsletterConfirmation>("/link-grants/newsletter-confirmation"),
    newsletterPreferencesByGrant: () =>
      get<NewsletterPreferences>("/link-grants/newsletter-preferences"),
    assistantCartByGrant: () => get<AssistantCart>("/link-grants/assistant-cart"),
    myWithdrawalForm: (id: string) =>
      /^[0-9a-f-]{36}$/.test(id)
        ? get<WithdrawalForm>(`/customer/orders/${id}/withdrawal`)
        : Promise.resolve(null),
    orderDocuments: (ref: string) =>
      ORDER_REF.test(ref) ? get<DocumentLinks>(`/orders/${ref}/documents`) : Promise.resolve(null),
    myDocuments: (id: string) =>
      /^[0-9a-f-]{36}$/.test(id)
        ? get<DocumentLinks>(`/customer/orders/${id}/documents`)
        : Promise.resolve(null),
  };
}

const TOKEN = /^[0-9a-f]{64}$/;
const ORDER_REF = /^(?:[0-9a-f]{64}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$/;

export const pageToken = (request: Request) =>
  request.headers.get("x-platform-page-token") ?? undefined;

export const grantPageToken = (request: Request) =>
  request.headers.get("x-platform-grant-page-token") ?? undefined;

/** The shop origin of this checkout origin (`checkout.demo.localhost` → `demo.localhost`). */
export function shopUrl(url: URL): string {
  return `${url.protocol}//${url.host.replace(/^checkout\./, "")}/`;
}

/**
 * Shop links of the account pages, which also render on the account origin
 * (`<slug>.<account domain>`), where the request host says nothing about the shop.
 */
export function accountLinks(shop: ShopModel | null, url: URL) {
  return {
    shopUrl: shop?.locales.find((l) => l.locale === shop.locale)?.href ?? shopUrl(url),
    withdrawUrl: shop?.withdrawal_url ?? "/withdraw",
  };
}

/** Countries of the tenant's markets (`cs-CZ` → `CZ`), for address forms. */
export function marketCountries(shop: ShopModel | null): string[] {
  const codes = (shop?.markets ?? [])
    .map((m) => m.locale.split("-")[1])
    .filter((c): c is string => typeof c === "string" && /^[A-Z]{2}$/.test(c));
  return codes.length > 0 ? [...new Set(codes)] : ["CZ", "SK"];
}

/** The messages islands need (they serialize props into the page): keys under `prefixes`. */
export function messages(m: Record<string, string>, ...prefixes: string[]): Record<string, string> {
  return Object.fromEntries(
    Object.entries(m).filter(([k]) => prefixes.some((p) => k.startsWith(p))),
  );
}
