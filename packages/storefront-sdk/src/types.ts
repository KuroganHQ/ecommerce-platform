/**
 * Storefront page models (spec §8.2), generated from the API's storefront OpenAPI document
 * (`openapi.storefront.json` → `schema.d.ts`, `make openapi`). This file only names them.
 */
import type { components } from "./schema";

type S = components["schemas"];

/** Spec §8.1: `{ amount_minor: 12900, currency: "CZK", formatted: "129,00 Kč" }`. */
export type Money = S["MoneyView"];
/** Responsive image: AVIF `srcset`, WebP/fallback candidates, intrinsic size (no CLS). */
export type Image = S["Image"];
export type Seo = S["Seo"];
/** Cache hints the edge reads from every page model (spec §8.2, A2). */
export type CacheHints = S["CacheHints"];
export type Link = S["Link"];
/** hreflang alternate (`cs-CZ` → URL of the same page there). */
export type Alternate = S["Alternate"];
export type MarketLink = S["MarketLink"];
export type DeliveryEstimate = S["DeliveryEstimate"];
export type SizeGuide = S["SizeGuide"];
/** General Product Safety Regulation information (EU 2023/988, art. 19). */
export type Gpsr = S["GpsrView"];
export type Parameter = S["ParameterView"];
export type ProductDetail = S["ProductDetail"];
export type MenuItem = S["MenuItem"];
export type ConsentPurpose = S["ConsentPurpose"];
export type ShopModel = S["ShopModel"];
export type StockState = S["StockState"];
/** Price with its Omnibus reference (A18): `reference_price` only when a reduction is claimed. */
export type Price = S["PriceView"];
export type ProductCard = S["ProductCard"];
export type Variant = S["VariantView"];
export type ProductOption = S["OptionView"];
export type ProductPage = S["ProductPage"];
export type Facet = S["FacetView"];
/** A category page or search results. */
export type ListingPage = S["ListingPage"];
export type HomePage = S["HomePage"];
/** One section of the home page; `type` selects its fields. */
export type HomeSection = S["HomeSectionView"];
/** A category with its picture and address. */
export type CategoryTile = S["CategoryTile"];
export type Recommendations = S["Recommendations"];
/** Where recommended products come from (`bought_together`, `bestsellers`, `personalized`, ...). */
export type RecommendationStrategy = S["Strategy"];
/** Typeahead (WP7): matching categories first, then products (`SearchHit`). */
export type SearchSuggest = S["Suggestions"];
/** Full search results with variant-correct facets (WP7, A23). */
export type SearchResult = S["SearchResult"];
export type SearchHit = S["SearchHit"];
export type CartLine = S["CartLineView"];
export type AssistantCart = S["AssistantCart"];
export type Cart = S["CartView"];

/** CMS and legal pages (`/pages/<slug>`) and the blog (WP13): content as typed blocks. */
export type CmsPage = S["CmsPage"];
export type BlogIndex = S["BlogIndex"];
export type BlogPost = S["BlogPost"];
export type BlogPostSummary = S["BlogPostSummary"];
/**
 * One content block. Render `rich_text.html` and `faq.items[].answer_html` unescaped (sanitized
 * by the platform); everything else is plain text.
 */
export type ContentBlock = S["BlockView"];

/** `GET /_p/cart` before anything was added: the edge answers without creating a cart. */
export interface EmptyCart {
  id: null;
  lines: never[];
  item_count: 0;
  coupon: null;
  subtotal: null;
  discount: null;
  total: null;
  vat: never[];
  vat_total: null;
  free_shipping_remaining: null;
}

export type CartState = Cart | EmptyCart;

/** Checkout origin only (WP9): the signed-in customer, addresses, sign-in result. */
export type Customer = S["CustomerView"];
export type Address = S["Address"];
export type AddressInput = S["AddressInput"];
export type SignInResult = S["SignInResult"];

/**
 * Consent (A20). Themes post `CookieChoice` (cookie purposes only, C9) to `/_p/consent` (see
 * `docs/decisions/consent-contract.md`); the account origin takes `ConsentChoice` (email purposes
 * only). `null` purposes were never asked.
 */
export type CookieChoice = S["CookieChoice"];
export type ConsentChoice = S["ConsentChoice"];
export type ConsentState = S["ConsentState"];
export type ConsentPurposes = S["Purposes"];

/** Checkout origin only (WP10): the one-page checkout, the order page, account orders. */
export type CheckoutView = S["CheckoutView"];
export type CheckoutAddress = S["CheckoutAddress"];
export type Company = S["Company"];
export type ShippingOption = S["ShippingOption"];
export type PaymentOption = S["PaymentOption"];
export type PaymentMethodKind = S["MethodKind"];
export type PickupPoint = S["PickupPoint"];
export type FoundPoints = S["FoundPoints"];
export type PacketaWidget = S["PacketaWidget"];
export type PlaceOrderInput = S["PlaceOrderInput"];
export type PlacedOrder = S["PlacedOrder"];
export type CheckoutReceipt = S["CheckoutReceipt"];
export type PaymentStart = S["PaymentStart"];
export type NextAction = S["NextAction"];
export type Order = S["OrderView"];
export type OrderPayment = S["PaymentView"];
/** Bank-transfer instructions with the QR code (WP11, A25). */
export type BankTransfer = S["BankTransferView"];
export type OrderSummary = S["OrderSummary"];
export type OrderPage = S["OrderPage"];
/** Newsletter (WP18): the pending sign-up behind a confirmation link (address masked). */
export type NewsletterConfirmation = S["Confirmation"];
/** Newsletter (WP18): the subscription behind a campaign email's token (preference page). */
export type NewsletterPreferences = S["Preferences"];
export type WithdrawalForm = S["WithdrawalForm"];
export type WithdrawalReceipt = S["WithdrawalReceipt"];
export type DeclareInput = S["DeclareInput"];
export type DocumentLinks = S["DocumentLinks"];
/** Reviews (WP16): published reviews, rating summary and the verification page on a product. */
export type ProductReviews = S["ProductReviews"];
export type PublicReview = S["PublicReview"];
export type RatingSummary = S["RatingSummary"];
/** Reviews (WP16): the order line behind a review link. */
export type ReviewInvitation = S["ReviewInvitation"];
/** What an earlier order would add to the cart now (`/order-again`). */
export type OrderAgainView = S["OrderAgainView"];
export type OrderAgainLine = S["OrderAgainLine"];
